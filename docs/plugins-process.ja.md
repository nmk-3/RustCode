# 外部プロセス型プラグイン(どの言語でも書けます)

[English](plugins-process.md)

RustCode のプラグインは、Rhai スクリプトのほかに、**別のプログラムとして動かす**ことができます。Python、JavaScript(Node.js)、Go、Rust、C#、PowerShell など、標準入出力を読み書きできる言語ならなんでも使えます。RustCode とは、標準入出力で JSON を 1 行ずつやり取りします(JSON-RPC 2.0)。

Rhai 版と同じ機能(エディターの操作、フォルダーの読み書き、外部プログラムの実行、通信、クリップボード、画面の部品など)を、同じ権限の仕組みで使えます。

> **安全についての大事な注意**
> 外部プロセス型は、RustCode の外で動く普通のプログラムです。`"process"` の権限を許可すると、そのプラグインは **あなたのアカウントでできることを何でもできます**(ファイルの読み書き、ネットワーク、ほかのプログラムの起動など)。`workspace.read` などほかの権限の宣言は、プラグインが自分で守る約束にすぎず、RustCode は外部プログラムの動きを制限できません。**信頼できる作者のプラグインだけを許可してください。**
> 許可はプラグインごとに確認画面で行い、拡張機能の画面から取り消せます。自動では許可されません(ひな形、サンプルも同じです)。

## 目次

1. [はじめ方](#1-はじめ方)
2. [plugin.toml](#2-plugintoml)
3. [権限と承認](#3-権限と承認)
4. [SDK(Python / JavaScript)](#4-sdkpython--javascript)
5. [通信の決まり](#5-通信の決まり)
6. [ホストの機能の一覧](#6-ホストの機能の一覧)
7. [非同期の処理と結果の受け取り](#7-非同期の処理と結果の受け取り)
8. [画面の部品](#8-画面の部品)
9. [ほかの言語で書く](#9-ほかの言語で書く)
10. [制限・終了・デバッグ](#10-制限終了デバッグ)

## 1. はじめ方

拡張機能の画面の「新規作成」を開き、ひな形の種類で **Python** か **JavaScript(Node.js)** を選びます。名前を入力して「作成」を押すと、`plugins\名前\` に次のファイルができます。

| ファイル | 内容 |
|---|---|
| `plugin.toml` | プラグインの定義(起動するコマンドと権限もここ) |
| `main.py` / `main.js` | プラグインの本体 |
| `rustcode.py` / `rustcode.js` | 通信を肩代わりする小さなライブラリ(編集不要) |

作成すると、実行を許可するかの確認が出ます。内容を確かめてから「許可する」を押してください(誤操作を防ぐため、押せるようになるまで少し待ちます)。許可すると起動し、コマンドパレットに「名前: あいさつを挿入」が出ます。

コードを編集したら、コマンドパレットの「プラグイン: 再読み込み」で反映されます。ほかの人が作ったフォルダーは、拡張機能の画面の「フォルダーからインストール」で取り込みます(取り込んだだけでは動かず、同じ確認が出ます)。

[`sdk\examples\`](https://github.com/nmk-3/RustCode/tree/main/sdk/examples) に、そのまま動く例があります。Windows 配布版には含まれています。Linux / macOS 配布版ではソースリポジトリから取得してください。アプリ内のひな形には SDK が含まれています。

| 例 | 内容 |
|---|---|
| `python-todo` | フォルダー全体の TODO / FIXME を探して木で表示し、押した行を開く(サイドバーの画面、ステータス、問題パネル、エクスプローラーの右クリック) |
| `js-json-tools` | JSON の整形・圧縮・キーの並べ替え結果を新しいタブに表示。壊れた JSON を「問題」パネルに出す(設定、右クリック、クイックピック) |
| `python-web-tools` | URL の内容を新しいタブで表示、パスやテキストのクリップボードへのコピー、外部プログラム(git)の実行(`network` / `clipboard` / `process`) |

## 2. plugin.toml

Rhai 版の書き方([PLUGINS.ja.md](../PLUGINS.ja.md))に、次の項目が加わります。

```toml
id = "my-plugin"
name = "私のプラグイン"
version = "1.0.0"
description = "説明"

runtime = "process"                  # 省略すると "rhai"
command = ["python", "main.py"]      # 起動するプログラムと引数
permissions = ["process", "workspace.read"]

[[settings]]                         # 設定画面に出る項目(プラグインから config.get で読む)
key = "keywords"
type = "string"                      # boolean | number | string | text | select
title = "集める言葉"
default = "TODO,FIXME"

[[commands]]
id = "scan"
title = "私のプラグイン: 調べる"
keybinding = "Ctrl+Alt+O"            # 省略できる

[[contributes.views]]                # サイドバー(sidebar)か下のパネル(panel)の画面
id = "board"
title = "ボード"
location = "sidebar"

[[contributes.menus]]                # 右クリックなどのメニュー
location = "editor/context"          # editor/context | explorer/context | editor/title
command = "scan"
selection = true                     # 選択があるときだけ(editor/context)
extensions = ["json"]                # この拡張子のときだけ
resource = "file"                    # any | file | folder(explorer/context)
```

- `runtime = "process"` には `command` と、`permissions` に `"process"` が必要です。足りないと読み込みの時点でエラーになります。
- `command[0]` が `/` か `\` を含めば、プラグインのフォルダーからの相対パスです(`["tools/server.exe"]`)。名前だけ(`"python"`、`"node"`)なら PATH から探します。**プラグインのフォルダーや今のフォルダーに同名のファイルがあっても拾いません**(確認の画面に出る名前と、実際に動くものが食い違わないようにするため)。拡張子は省略できます(`.exe` `.com` `.cmd` `.bat` の順)。
- 起動するときの作業フォルダーはプラグインのフォルダーです。環境変数 `RUSTCODE_PLUGIN_ID` と `RUSTCODE_PLUGIN_DIR` が入ります。`PYTHONUTF8=1` も付くので、日本語版の Windows でも Python は UTF-8 で読み書きします。 さらに、開いているフォルダーに左右されないように、`NoDefaultCurrentDirectoryInExePath=1` と、git の設定を環境変数で固めるための `GIT_CONFIG_COUNT` `GIT_CONFIG_KEY_n` `GIT_CONFIG_VALUE_n`(`core.fsmonitor=false` `core.hooksPath=/dev/null` `safe.bareRepository=explicit`)が付きます。プラグインが自分で git を起動しても、リポジトリの設定のプログラムは動きません(代わりに git のフックは動きません)。
- `[[commands]]` の `function` を省略すると、`id` の `-` を `_` にした名前になります。外部プロセス型では `function` は通知されるだけで、コマンドは `id` で見分けます。
- テーマ、言語の定義(`[[contributes.languages]]`)、スニペット(`[[contributes.snippets]]`)は、コードを書かずに `plugin.toml` だけで追加できます。権限の許可がなくても読み込まれます。

## 3. 権限と承認

`permissions` に宣言できるのは次の 6 つです。

| 権限 | できること |
|---|---|
| `workspace.read` | 開いているフォルダー内のファイルの一覧・検索・読み込み |
| `workspace.write` | 開いているフォルダー内のファイルの作成・変更・名前の変更・削除 |
| `fs` | PC 内のどこでもファイルを操作する(`C:\…` や `/…` などの絶対パス) |
| `process` | 外部プログラムの実行。**外部プロセス型の起動にも必要**です |
| `network` | HTTP / HTTPS の通信 |
| `clipboard` | クリップボードの読み書き |

- 宣言したのに許可されていない権限の機能は、`-32001`(DENIED)のエラーで断られます。
- 許可は `data\plugin-permissions.json` に、プラグインの ID、フォルダー、起動する `command`、権限の組み合わせとともに保存されます。**権限の組み合わせや `command` が変わると、もう一度確認します**(スクリプトの中身が変わっても聞き直しません)。
- 起動時は、許可待ちのプラグインがあることを通知するだけです。確認の画面は、作成・インストール・有効化・コマンドの実行・カードのリンクから開きます。取り消しは拡張機能の画面で行います。
- 外部プロセス型が RustCode の API 経由でできないこと: RustCode の設定フォルダー(`data\`)やほかのプラグインのフォルダー、`.git` の変更(ホストの関数を通した場合)。ただし、プロセス自身が直接ファイルを開く場合は、この制限は効きません(上の注意を参照)。
- 別のプラグインのコマンドを `commands.run` で呼べるのは、自分に許可されている権限の範囲のコマンドだけです。

## 4. SDK(Python / JavaScript)

[`sdk\python\rustcode.py`](https://github.com/nmk-3/RustCode/blob/main/sdk/python/rustcode.py) と [`sdk\javascript\rustcode.js`](https://github.com/nmk-3/RustCode/blob/main/sdk/javascript/rustcode.js) は、通信の部分を引き受ける 1 ファイルのライブラリです。標準ライブラリだけで動き、プラグインのフォルダーにコピーして使います(ひな形には入っています)。

> **注意**
> - 外部呼び出しは非同期です。送信時の選択位置と `editor.replaceSelection` が実際に変更する選択位置は一致するとは限りません。`path` の指定は同一ファイル内の選択変更を検出しません。
> - 以下の外部ひな形では結果だけを新しいタブに開きます。以前作成したひな形や第三者プラグインは自動更新されません。
> - Linux のファイル名のうち UTF-8 で可逆に表現できないものは、ファイル一覧・検索に含めません。

### Python

```python
import rustcode

@rustcode.command("hello")                    # plugin.toml の [[commands]] の id
def hello(context, arg):
    if context.get("selectionTruncated", True):
        rustcode.window.notify("選択内容が省略されたため、新しいタブは作成しません")
        return
    name = context["selection"] or "世界"
    rustcode.editor.new_document(f"こんにちは、{name}!")

@rustcode.on("save")                          # イベント
def on_save(context, data):
    print("保存:", context["name"])           # print() は「出力」パネルに出る

@rustcode.on_ui                               # command のない部品の操作
def on_ui(event, context):
    ...

rustcode.run()                                # 最後に呼ぶ
```

- 依頼は、結果が出るまで待ってから値を返します(例外は `rustcode.RustCodeError`。`.code` にエラー番号)。待っている間に届いた呼び出しは、今の関数が終わってから順に処理されます。
- 名前は Python 風です(`editor.replace_selection`、`workspace.read_file`、`window.quick_pick` …)。引数も同じ名前の小文字とアンダースコアです。
- 結果が何度も届く依頼は、コールバックを渡します: `rustcode.process.spawn(["git", "log"], callback)`、`rustcode.timers.start(callback, 1000, repeat=True)`。コールバックには `{"task", "ok", "value", "error", "done", "context"}` が渡されます。
- 例外が出ても、プラグインは止まりません。トレースバックは「出力」パネルに、コマンドの失敗は通知にも出ます。
- 上の一覧にない機能も `rustcode.call("メソッド名", 引数名=値)` で呼べます。

### JavaScript(Node.js)

```js
const rustcode = require("./rustcode");

rustcode.command("hello", async (context, arg) => {
  if (context.selectionTruncated !== false) {
    await rustcode.window.notify("選択内容が省略されたため、新しいタブは作成しません");
    return;
  }
  const name = context.selection || "世界";
  await rustcode.editor.newDocument(`こんにちは、${name}!`);
});

rustcode.on("save", async (context, data) => {
  console.log("保存:", context.name);        // console.log は「出力」パネルに出る
});

rustcode.onUi(async (event, context) => {});

rustcode.run();
```

- 依頼は Promise を返します(失敗は `RustCodeError`、`.code` にエラー番号)。ハンドラーは並行して動くので、順序が大事な処理は `await` でつなげてください。
- 名前は JavaScript 風です(`editor.replaceSelection`、`workspace.readFile`、`window.quickPick` …)。Node の `process` と重ならないよう、外部プログラムの実行は **`rustcode.processes`** です。
- 結果が何度も届く依頼: `await rustcode.processes.spawn(["git", "log"], callback)`、`await rustcode.timers.start(callback, 1000, true)`。
- `rustcode.call("メソッド名", {引数})` で、一覧にない機能も呼べます。

## 5. 通信の決まり

- 標準入力と標準出力で、**1 行に 1 つの JSON** を送り合います(UTF-8、改行は `\n`)。
- プラグインが標準出力に書いた JSON でない行は、「出力」パネルに `出力: …` と記録されます。標準エラー出力の行は、そのまま「出力」パネルに出ます(UTF-8 でなければ Shift_JIS とみなします)。**`print` で通信を壊さないよう、SDK は標準出力を標準エラーに切り替えています。**
- プラグインから届く 1 行の上限は 32 MB です。超えるとプラグインを止めます。
- 形式は JSON-RPC 2.0 です(`"jsonrpc": "2.0"` は省略してもかまいません)。`id` のある依頼には返事を返し、`id` のない通知には返事をしません(通知が失敗したときは「出力」パネルに理由が出ます)。`id` は文字列か数値です。

### 起動の流れ

1. RustCode がプログラムを起動し、すぐに `initialize` を送ります。

```json
{"jsonrpc":"2.0","id":"initialize","method":"initialize","params":{
  "protocol":1,
  "plugin":{"id":"my-plugin","name":"私のプラグイン","dir":"C:\\...\\plugins\\my-plugin"},
  "permissions":["process","workspace.read"],
  "commands":["scan"]}}
```

2. プラグインは **受け取りたいイベントの一覧を返します**。

```json
{"jsonrpc":"2.0","id":"initialize","result":{"events":["save","open"]}}
```

イベント名: `startup` `open` `save` `change` `close` `activeEditor` `config` `workspace`。返事より前に起きたイベントは(`change` を除き、最大 100 個まで)溜めておき、返事のあとに、受け取ると答えたものだけ届けます。`change` は入力のたびに起きるので、本当に必要なときだけ宣言してください。10 秒たっても返事がなければ「出力」パネルに知らせます。

### RustCode からプラグインへ

どれも `id` を持つ依頼です(`"command:1"` のような文字列)。**処理が終わったら、その `id` で返事をしてください**(`result` は何でもかまいません。失敗は `error`)。返事は遅れてかまいません。順番どおりである必要もありません。コマンドと画面の操作が `error` で終わると、利用者にも通知します。

| method | params | いつ |
|---|---|---|
| `command` | `{id, function, arg, context}` | コマンドを実行した。`id` は短いコマンド ID、`arg` はメニューなどから渡された値(なければ null) |
| `event` | `{name, data, context}` | 受け取ると答えたイベント。`data` はイベントごとの値 |
| `ui` | `{event, context}` | `command` を持たない部品の操作。`event` は後述 |

通知(返事は要りません)は次の 2 つです。

| method | params | いつ |
|---|---|---|
| `task` | `{task, ok, value / error, done, context}` | 結果が何度も届く依頼の続き(後述) |
| `shutdown` | `{}` | 終了してください。0.5 秒たっても終わらなければ、子プロセスごと強制的に止めます |

**`context`**(呼び出した時点のエディターの状態):

```json
{"path":"C:\\work\\a.txt","name":"a.txt","language":"Plain Text","line":3,"col":5,
 "selection":"選択中の文字","selectionTruncated":false,"workspace":"C:\\work"}
```

- ファイルがなければ `path` は `""`。`line` `col` は 1 から。本文は大きいので含まれません。必要なら `editor.getText` で読みます。`selection` は 1 MB まで(超えたら `selectionTruncated`)で、全部は `editor.getSelection` で読めます。
- **非同期に届いた結果で編集するときは、`path` を指定してください。** 待っている間に別のファイルに切り替わっていたら、`editor.setText` などは失敗し、違うファイルを書き換えません。

**`ui` の `event`**:

```json
{"plugin":"my-plugin","view":"board","widget":"items","kind":"select","value":"3","command":null,"arg":null}
```

`kind` は `click`(ボタン)`change`(入力・チェック・ドロップダウンの値が変わった)`submit`(入力欄で Enter)`select`(一覧・木・表の項目)`open`(画面が最初に表示された)。`view` が `""` のものは、拡張機能のカードのパネルです。部品に `command` を付けておくと、`ui` ではなく、そのコマンドが `command` として届きます(ボタンの `arg` は `arg` に、そのほかは `{view, widget, kind, value, arg}` が `arg` に入ります)。

**`event` の `data`**: `open` `save` `close` `activeEditor` は `{path}`、`config` は `{key, value}`(設定が変わった)、そのほかは null です。今のファイルや選択は `context` で分かります。

### プラグインから RustCode へ

`id` を付ければ返事が返り、付けなければ通知(返事なし)になります。

```json
{"jsonrpc":"2.0","id":7,"method":"workspace.readFile","params":{"path":"src/main.rs"}}
{"jsonrpc":"2.0","id":7,"result":"fn main() {}\n"}
{"jsonrpc":"2.0","id":8,"error":{"code":-32001,"message":"workspace.read の権限が許可されていません"}}
```

| code | 意味 |
|---|---|
| -32602 | 引数が不正 |
| -32601 | 知らない method |
| -32001 | 権限がない(DENIED) |
| -32002 | 失敗した(FAILED。ファイルがない、フォルダーが開かれていない、など) |
| -32003 | 読み書きの失敗(IO) |
| -32004 | 大きさや数の上限を超えた(LIMIT) |
| -32005 | 今は使えない(UNAVAILABLE) |

返事は、依頼を出した順に返るとは限りません(時間のかかる依頼は、あとから返ります)。プラグインを書くときは、`id` で見分けてください。

## 6. ホストの機能の一覧

`params` の名前は camelCase です。権限が必要なものは、右の列に書きます。結果の列の「→」が、`result` の値です。

### エディター・ウィンドウ(権限なし)

| method | params | 結果 |
|---|---|---|
| `editor.get` | | → `{path, name, language, line, col, selection, text, workspace}` |
| `editor.getText` / `editor.getSelection` | | → 文字列 |
| `editor.setText` | `text`, `path?` | 表示中のファイルの全文を置き換える |
| `editor.replaceSelection` | `text`, `path?` | 選択範囲を置き換える(選択がなければ挿入) |
| `editor.goto` | `line`, `col` | 1 から数える |
| `editor.open` | `path` | ファイルを開く(フォルダーの外は `fs` が必要。開いたタブの本文は `workspace.read` か `fs` がないと `editor.getText` などで読めない) |
| `editor.newDocument` | `text`, `language?` | 内容を持つ、名前のない新しいタブを開く(結果の表示用)。`language` は `"json"` `"diff"` `"rust"` などの名前か拡張子。8 MB まで。1 回の呼び出しで `file.new` と合わせて 2 回まで |
| `editor.setDecorations` | `decorations`, `path?` | 行や範囲の装飾。`{line, col?, endLine?, endCol?, kind: highlight\|underline\|line\|gutter\|after, color?, hover?, text?}`(`color` は `#RRGGBB` か `error` `warning` `info` `success` `accent`、`text` は `after` で行末に出す文字)。空の配列で消す |
| `editor.setDiagnostics` | `diagnostics`, `path?` | 「問題」パネルと波線。`{line, col?, endLine?, endCol?, severity: error\|warning\|info\|hint, message}` |
| `languages.setCompletions` | `language`, `items` | 入力候補。`language` は拡張子か `"*"`。`{label, insert?, detail?}` |
| `commands.run` | `command`, `arg?` | 別のコマンドを実行する(完全な ID: `plugin.<id>.<コマンド>` または組み込み)。`file.save` はディスクを書き換えるので `workspace.write`(フォルダーの外のファイルなら `fs`)が要る |
| `window.notify` | `message` | 通知 |
| `log` | `message` | 「出力」パネルに記録 |
| `window.setStatus` | `id?`, `text`, `tooltip?`, `command?` | ステータスバーの項目(`id` ごとに 1 つ。`text` が `""` なら消す) |
| `window.setPanel` | `widgets` | 拡張機能のカードのパネル |
| `window.setView` | `view`, `widgets` | `[[contributes.views]]` の画面の内容 |
| `window.viewValues` | `view?` | → 入力部品の現在の値 `{部品の id: 値}` |
| `window.showView` | `view` | 画面を開く |
| `window.quickPick` | `items`, `title?`, `placeholder?`, `multiple?` | **非同期** → 選んだ値(`multiple` なら配列)か null。項目は文字列か `{label, description?, detail?, value?}` |
| `window.inputBox` | `title?`, `prompt?`, `value?`, `placeholder?`, `password?` | **非同期** → 文字列か null |
| `window.confirm` | `message`, `title?`, `buttons?` | **非同期** → 押したボタンの文字列か null |

### 設定・保存・タイマー(権限なし)

| method | params | 結果 |
|---|---|---|
| `config.get` | `key` | `[[settings]]` の現在の値 |
| `storage.get` / `storage.set` / `storage.keys` | `key` / `key`, `value`(null で削除) / | プラグインごとの保存領域(アプリを終了しても残る) |
| `timers.start` | `delayMs`, `repeat?` | **ストリーム** → `{task}`。`repeat` でなければ、`delayMs` 後に 1 回だけ `task` の通知(`done: true`)が届く |
| `tasks.cancel` | `task` | 非同期の処理やタイマーを止める |

### フォルダー内のファイル(`workspace.*`)

パスは、開いているフォルダーからの相対パス(`/` 区切り)です。フォルダーの外や、リンク・ジャンクションの先、`data\` やほかのプラグインのフォルダーは扱えません。

| method | params | 権限 | 結果 |
|---|---|---|---|
| `workspace.root` | | なし | → フォルダーのパスか `""` |
| `workspace.list` | `path?`, `recursive?` | `workspace.read` | **非同期** → `[{name, path, isDir, size}]`。`.gitignore` の対象と `.git` は含まない |
| `workspace.findFiles` | `pattern`, `limit?` | `workspace.read` | **非同期** → パスの配列(glob) |
| `workspace.search` | `query`, `regex?`, `caseSensitive?`, `include?`, `limit?` | `workspace.read` | **非同期** → `[{path, line, col, endCol, text}]` |
| `workspace.readFile` | `path` | `workspace.read` | → 文字列(UTF-8 / Shift_JIS を判定、改行は `\n`)。16 MB まで |
| `workspace.stat` | `path` | `workspace.read` | → `{exists, isFile, isDir, size, modifiedMs}` |
| `workspace.writeFile` | `path`, `text` | `workspace.write` | 既存のファイルの文字コードと改行は保たれる |
| `workspace.createDir` | `path` | `workspace.write` | |
| `workspace.rename` | `from`, `to` | `workspace.write` | |
| `workspace.delete` | `path`, `permanent?` | `workspace.write` | **非同期**。既定はごみ箱 |

### PC 内のファイル(`fs.*`、`fs` 権限)

`C:\...` のようなドライブつきの絶対パスだけを受け付けます(ネットワークの場所は `network` を使います)。`fs.readFile` `fs.writeFile` `fs.list` `fs.stat` `fs.createDir` `fs.rename`(`from` `to`)`fs.delete`(`permanent?`)。結果は `workspace.*` と同じ形です。**どの権限でも、`data\` とほかのプラグインのフォルダーは変更できません。**`data\` の中は読むこともできません(ほかのプラグインの保存領域や設定の値があるため)。

### 外部プログラム(`process` 権限)

| method | params | 結果 |
|---|---|---|
| `process.exec` | `command`(配列), `cwd?`, `stdin?`, `timeoutMs?` | **非同期** → `{code, stdout, stderr, truncated}`。`cwd` とプログラムの場所にネットワークの場所は指定できません |
| `process.spawn` | `command`(配列), `cwd?` | **ストリーム** → `{task}` |
| `process.write` | `task`, `data?`, `close?` | `spawn` した相手の標準入力に送る。`close` で入力を閉じる |

- `command` は文字列の配列です(`["git", "status"]`)。シェルは通さないので、引用符の心配は要りません。
- `process.spawn` の `task` には `{type: "stdout"\|"stderr", data}` が届き、最後に `{type: "exit", code}` が `done: true` で届きます。`tasks.cancel` でキャンセルに成功した場合、子プロセスも止まり、SDK はコールバックを解除します。キャンセル後の終了通知には依存しないでください。Python では `rustcode.process.write(task, close=True)` でデータを送らずに標準入力だけを閉じられます。
- 起動した子は、プラグインを止めたとき(無効化・再読み込み・アプリの終了)に残りません。

### ネットワーク(`network` 権限)

| method | params | 結果 |
|---|---|---|
| `http.request` | `url`, `method?`, `headers?`, `body?`, `timeoutMs?` | **非同期** → `{status, headers, body, truncated}` |

`http://` と `https://` だけです。応答は 16 MB まで、時間の上限は既定で 30 秒(最大 5 分)です。

### クリップボード(`clipboard` 権限)

`clipboard.readText` → 文字列、`clipboard.writeText`(`text`)。

## 7. 非同期の処理と結果の受け取り

時間のかかる依頼(フォルダーの走査、プログラムの実行、通信、ダイアログ)を、RustCode は **画面を止めずに別のスレッドで**行います。プラグインから見ると、次の 3 通りです。

1. **すぐ返る**: `result` がその場で返ります(`editor.getText` など)。
2. **あとで返る(非同期)**: 結果が出たときに、依頼の `id` への返事が返ります。それまでほかの依頼も出せます。Python の SDK は返事を待って戻り、JavaScript の SDK は Promise が解決します。
3. **何度も届く(ストリーム)**: すぐに `{"task": 7}` が返り、あとで **`task` の通知** が届きます。

```json
{"method":"task","params":{"task":7,"ok":true,"value":{"type":"stdout","data":"abc\n"},"done":false,"context":{...}}}
{"method":"task","params":{"task":7,"ok":true,"value":{"type":"exit","code":0},"done":true,"context":{...}}}
{"method":"task","params":{"task":7,"ok":false,"error":{"code":-32002,"message":"..."},"done":true,"context":{...}}}
```

- `done: true` で、その `task` は終わりです。
- プラグインごとの同時の処理は 64 個までです。超えると依頼は -32004(LIMIT)で断られます。
- 無効化・再読み込み・アプリの終了では、走っている処理がすべて中止されます。

## 8. 画面の部品

`window.setPanel` / `window.setView` に渡す `widgets` は、次の部品の配列です。`type` で種類を決めます。

| type | 主な項目 |
|---|---|
| `label` | `text`, `tone`(`normal` `dim` `info` `success` `warning` `error`) |
| `heading` | `text` |
| `separator` | |
| `button` | `id`, `text`, `command`, `arg`, `primary` |
| `input` | `id`, `label`, `value`, `placeholder`, `multiline` |
| `checkbox` | `id`, `label`, `checked` |
| `dropdown` | `id`, `label`, `options`, `selected` |
| `list` | `id`, `items`: `[{id, label, detail, icon}]` |
| `tree` | `id`, `nodes`: `[{id, label, detail, icon, expanded, children}]` |
| `table` | `id`, `columns`, `rows` |
| `progress` | `value`(0〜1), `label` |
| `markdown` | `text` |
| `slider` | `id`, `label`, `min`, `max`, `step`, `value` |
| `row` | `children`(横に並べる) |
| `section` | `id`, `title`, `expanded`, `children`(折りたためるまとまり) |
| `canvas` | `id`, `width`, `height`, `shapes`(図形を描く。押した位置が `select` で届く) |

入力・チェック・ドロップダウン・一覧・木・表には、`command` と `arg` も付けられます。付けると、操作したときにそのコマンドが実行されます。付けなければ `ui` の呼び出しになります(`kind` は `change` `submit` `select`)。くわしい形と上限は [plugins-ui.ja.md](plugins-ui.ja.md) を見てください。

画面の内容は、`window.setView` を呼ぶたびに、まるごと置き換わります。入力した文字は `window.viewValues` で読めます。

## 9. ほかの言語で書く

SDK は、決まりを包んだだけです。どの言語でも、次の流れで書けます。

1. 標準入力から 1 行ずつ読み、JSON として解釈する。
2. `initialize` に、受け取りたいイベントを答える。
3. `command` `event` `ui` が届いたら処理して、同じ `id` で返事をする。
4. 依頼は、標準出力に 1 行の JSON で書いて、すぐに `flush` する。デバッグの表示は標準エラー出力へ。
5. `shutdown` が届いたら(標準入力が閉じたときも)終了する。

PowerShell の最小の例(`command = ["powershell", "-NoProfile", "-File", "main.ps1"]`、`permissions = ["process"]`):

```powershell
[Console]::InputEncoding = [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
while ($null -ne ($line = [Console]::In.ReadLine())) {
    $message = $line | ConvertFrom-Json
    switch ($message.method) {
        'initialize' {
            @{ jsonrpc = '2.0'; id = $message.id; result = @{ events = @() } } | ConvertTo-Json -Compress -Depth 5
        }
        'command' {
            @{ jsonrpc = '2.0'; method = 'window.notify'; params = @{ message = 'PowerShell から' } } | ConvertTo-Json -Compress -Depth 5
            @{ jsonrpc = '2.0'; id = $message.id; result = $null } | ConvertTo-Json -Compress -Depth 5
        }
        'shutdown' { exit 0 }
    }
}
```

依頼の返事を待つ必要があるとき(たとえば `editor.getText` の結果を使うとき)は、自分の依頼に付けた `id` の返事が届くまで、標準入力を読み続けます。その間に届いた別の呼び出しは、あとで処理できるように取っておいてください(SDK のやり方が参考になります)。

## 10. 制限・終了・デバッグ

- **プロセスの終了処理:** 無効化・再読み込み・アプリの通常終了では、`shutdown` を送って 0.5 秒待ち、それでも動いていれば所有する子プロセス群をまとめて強制終了します。
  - **Windows:** Job Object で管理しているため、アプリが強制終了された場合も子・孫プロセスは残りません。
  - **Linux:** 通常終了時はプロセスグループ単位で停止し、直下の子プロセスには `PR_SET_PDEATHSIG` による親終了通知を設定します（グループを離れた子孫や独立起動したプロセスは保証対象外）。
  - **macOS:** 通常終了時は所有するプロセスグループを停止します（強制終了時の自動停止保証はなく、切り離された子孫の停止も保証しません）。
- プラグインが終了したり落ちたりすると、終了コードと最後のエラー出力が、拡張機能の画面と「出力」パネルに出ます。自動では再起動しません(「プラグイン: 再読み込み」で起動し直します)。標準出力を閉じたまま動き続けるプラグインは、2 秒後に止めます。
- RustCode が送ったものをプラグインが読まずに 64 MB 溜まると、プラグインを止めます。逆に、プラグインの出力を RustCode が処理しきれないときは、読むのを待たせるので、プラグインの出力が詰まります(止まるわけではありません)。
- **デバッグ**: `print`(Python)や `console.log`(Node)の出力、標準エラー出力、例外のトレースバックは、「出力」パネルに `[プラグイン ID]` つきで出ます。通信そのものを確かめたいときは、ターミナルで `python main.py` と実行して、`{"jsonrpc":"2.0","id":"initialize","method":"initialize","params":{"protocol":1,"plugin":{"id":"x","name":"x","dir":"."},"permissions":[],"commands":[]}}` を貼り付けると、返事が見られます。
- 起動できないとき(`python` が PATH にない、など)は、理由が拡張機能の画面に出ます。ひな形を作るときにも、そのプログラムが見つからなければ知らせます。
- 通信の版は `initialize` の `protocol`(今は 1)です。互換性のない変更をするときは、この番号が上がります。
