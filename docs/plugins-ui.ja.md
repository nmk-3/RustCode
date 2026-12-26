# プラグインの画面(UI)リファレンス

[English](plugins-ui.md)

プラグインが画面に出せるもの(パネル・サイドバー・ダイアログ・ステータスバー・メニュー・設定・本文の飾り・問題)の
データの形と、操作が届く仕組みをまとめます。Rhai と外部プロセス(Python / JavaScript など)で **形は同じ** です。
Rhai ではマップ `#{ ... }` と配列 `[ ... ]` を、外部プロセスでは JSON を渡します。

権限の考え方や、ファイル・プロセス・通信の API は [PLUGINS.ja.md](../PLUGINS.ja.md) と
[plugins-process.ja.md](plugins-process.ja.md) を見てください。この文書の機能はどれも **権限なしで使えます**。

- 画面の呼び出し名(外部プロセスの JSON-RPC のメソッド名 / Rhai の関数名)

| 目的 | メソッド | Rhai |
| --- | --- | --- |
| 拡張機能のカードのパネル | `window.setPanel {widgets}` | `set_panel([...])` |
| 画面(`[[contributes.views]]`)の内容 | `window.setView {view, widgets}` | `set_view("id", [...])` |
| 画面を開く | `window.showView {view}` | `show_view("id")` |
| 入力欄などの現在の値 | `window.viewValues {view}` | `view_values("id")` |
| ステータスバー | `window.setStatus {id, text, tooltip, command}` | `set_status(...)` |
| 選択 | `window.quickPick {title, placeholder, items, multiple}` | `quick_pick(...)` |
| 文字の入力 | `window.inputBox {title, prompt, value, placeholder, password}` | `input_box(...)` |
| 確認 | `window.confirm {title, message, buttons}` | `confirm(...)` |
| 本文の飾り | `editor.setDecorations {path?, decorations}` | `set_decorations(...)` |
| 問題への指摘 | `editor.setDiagnostics {path?, diagnostics}` | `set_diagnostics(...)` |

---

## 1. 部品(Widget)

`set_panel` / `set_view` には **部品の配列** を渡します。各部品は `type` で種類を決めるマップです。
数値や真偽値で書いた `text` `label` `detail` `title` と、表の `rows` `columns`、`options` は、自動で文字列になります。

```rhai
set_view("main", [
    #{ type: "heading", text: "プロジェクト" },
    #{ type: "input", id: "name", label: "名前", placeholder: "例: my-app", command: "create" },
    #{ type: "row", children: [
        #{ type: "button", text: "作成", primary: true, command: "create" },
        #{ type: "button", text: "取り消し", command: "cancel" },
    ]},
]);
```

### 共通

- **`command`**: そのプラグインの `[[commands]]` の `id`(短い ID)。指定すると、操作したときにそのコマンドが実行されます。
  自分のコマンド以外を指定すると、`set_view` / `set_panel` がエラーになります。
- **`command` がない部品** の操作は、`on_ui(event)` に届きます(後述)。
- **`arg`**: 好きな JSON を持たせられます。コマンドで受け取れます(ボタンは `command_arg()` がそのまま `arg`)。
- 入力欄・チェックボックス・ドロップダウン・スライダーは、値を定義に書かない(`value` / `checked` / `selected` を省略する)と、
  再描画しても **利用者が入力した値が残ります**。書くと、その値で上書きします。

### 一覧

| type | 主なフィールド | 説明 |
| --- | --- | --- |
| `label` | `text`, `tone` | 文章。`tone`: `normal`(既定) `dim` `info` `success` `warning` `error` |
| `heading` | `text` | 見出し |
| `separator` | | 区切り線 |
| `button` | `id`, `text`, `command`, `arg`, `primary` | ボタン。`primary: true` で目立つ色 |
| `input` | `id`, `label`, `value`, `placeholder`, `multiline`, `command`, `arg` | 入力欄。Enter(複数行は Ctrl+Enter)で確定 |
| `checkbox` | `id`, `label`, `checked`, `command`, `arg` | チェックボックス |
| `dropdown` | `id`, `label`, `options`, `selected`, `command`, `arg` | 選択肢(`options` は文字列の配列) |
| `slider` | `id`, `label`, `min`, `max`, `step`, `value`, `command`, `arg` | つまみ。`min < max` が必須。`step` 0 は刻みなし。**離したときに 1 回** 知らせる |
| `list` | `id`, `items`, `command`, `arg` | 一覧。`items`: `{id, label, detail, icon}`。`id` を省くと `label` |
| `tree` | `id`, `nodes`, `command`, `arg` | 木。`nodes`: `{id, label, detail, icon, expanded, children}`(深さ 8 段まで) |
| `table` | `id`, `columns`, `rows`, `command`, `arg` | 表。`rows` は文字列の配列の配列。行を押すと行番号を知らせる |
| `progress` | `value`, `label` | 進み具合。`value` は 0.0〜1.0。省略すると動き続ける表示 |
| `markdown` | `text` | Markdown(見出し・太字・コード・表・引用・一覧・リンク)。画像は読み込まない |
| `row` | `children` | 横に並べる |
| `section` | `id`, `title`, `expanded`, `children` | 見出しつきの、折りたためるまとまり(既定は開いた状態) |
| `canvas` | `id`, `width`, `height`, `shapes`, `command`, `arg` | 図形を自由に描く面(後述) |

アイコン(`list` / `tree` の `icon`、画面の `icon`)は、次のどれかです。
`puzzle star heart list check clock bug database globe terminal bolt book tag pin grid chart refresh chat eye flag bulb search branch gear plus trash play error warning info bell folder file preview`。
`"file:main.rs"` のようにするとそのファイルの種類の絵、2 文字以内の文字(絵文字など)はそのまま表示されます。
知らない名前は既定の絵になります。

markdown のリンクは `http` / `https` / `mailto` だけで、押すと **行き先を見せて確認** します
(通信の権限がないプラグインが、リンクの URL に内容を入れて送らせないため)。

### canvas(図形)

`shapes` は図形の配列です。座標は左上が原点で、単位は点です。`width` を省くと幅いっぱい、指定した幅が入らないときは縮めて描きます。
`height` の既定は 120、幅・高さは 1〜4000 に収められます。押すと、押した位置を **定義の座標で** `{x, y}` として `select` で知らせます。

| kind | フィールド |
| --- | --- |
| `rect` | `x y w h fill stroke width radius` |
| `circle` | `x y r fill stroke width` |
| `line` | `points: [[x,y],...] color width` |
| `polygon` | `points fill stroke width`(塗れるのは凸の多角形だけ) |
| `text` | `x y text color size align`(`align`: `left` `center` `right`。`y` は文字の上端) |

色は `"#RRGGBB"` `"#RRGGBBAA"`、またはテーマの色の名前
`text dim accent error warning info success background border` です(テーマを変えると追従します)。

```rhai
set_view("chart", [#{ type: "canvas", id: "bars", height: 80, command: "pick", shapes: [
    #{ kind: "rect", x: 0, y: 0, w: 300, h: 80, fill: "background", stroke: "border" },
    #{ kind: "rect", x: 10, y: 30, w: 40, h: 50, fill: "accent", radius: 3 },
    #{ kind: "text", x: 10, y: 8, text: "売上", color: "dim", size: 12 },
]}]);
```

### 上限

1 つの画面に置ける部品は 500 個、一覧・木・表・図形などの項目は合計 5,000 個、入れ子は 8 段、
画面の定義は 2 MB、`arg` の合計は 1 MB までです。超えると `set_view` / `set_panel` がエラーになります
(画面は直前の内容のまま残ります)。文字は 1 つ 2,000 文字(markdown と入力欄の値は 20,000 文字、`id` は 200 文字)で切り詰められます(長い文字列は、毎フレーム描くと画面が止まるためです)。

---

## 2. 操作の受け取り

操作は次の 2 通りで届きます。

### (1) `command` がある部品 → そのコマンドが実行される

- **ボタン**: `command_arg()`(外部プロセスではコマンドの `arg`)は、部品の `arg` そのままです。
- **ほかの部品**(入力欄・チェックボックス・ドロップダウン・スライダー・一覧・木・表・canvas): 引数は次のマップです。

```json
{ "view": "main", "widget": "name", "kind": "submit", "value": "入力した文字", "arg": <部品の arg> }
```

入力欄は、文字を打っている途中では `command` を実行せず(値は `on_ui` に `change` として届く)、
**Enter(複数行は Ctrl+Enter)で確定したときに** `kind: "submit"` で実行します。

### (2) `command` がない部品 → `on_ui(event)` が呼ばれる

```rhai
fn on_ui(e) {
    // e.plugin  e.view  e.widget  e.kind  e.value  e.command  e.arg
    if e.kind == "open" { set_view("main", [ ... ]); }
    if e.widget == "name" && e.kind == "change" { set_status("入力中: " + e.value); }
}
```

| `kind` | いつ | `value` |
| --- | --- | --- |
| `open` | 画面が **初めて表示された**(サイドバー・パネルの画面。起動後 1 回) | なし |
| `click` | ボタンを押した | なし |
| `change` | 入力欄・チェックボックス・ドロップダウン・スライダーの値が変わった | 新しい値 |
| `submit` | 入力欄で Enter / Ctrl+Enter | 入力した文字 |
| `select` | 一覧・木の項目、表の行、canvas を押した | 項目の `id`(表は **0 から数えた行番号**、canvas は `{x, y}`) |

`view` は画面の `id` です。拡張機能のカードのパネルは `""` です。`change` を受けた時点で、
`view_values("画面の id")` の値(`{部品の id: 値}`)も新しくなっています。拡張機能のカードのパネルの値は `panel_values()` です。

---

## 3. 画面(`[[contributes.views]]`)

```toml
[[contributes.views]]
id = "main"
title = "プロジェクト"
icon = "folder"        # 省略可。上のアイコン名
location = "sidebar"   # "sidebar"(既定。アクティビティバーのアイコン)か "panel"(下部パネルのタブ)
```

- `sidebar` はアクティビティバーにアイコンが並び、押すとサイドバーに出ます。`panel` は「問題」「出力」の隣のタブです。
- 画面の内容は `set_view("main", [...])` で決めます。最初に表示されたとき `on_ui` に `open` が届くので、ここで内容を作ります。
- コマンドパレットに「表示: (画面の title)」が追加されます。Rhai から開くには `show_view("main")` です。
- 権限の承認待ちのプラグインや、読み込みに失敗したプラグインの画面には、動かない理由が表示されます(承認待ちなら「権限を確認」ボタン)。
- 画面の内容は共有して描くので、数百個の部品があっても毎フレームの負担は小さくなっています。

---

## 4. ダイアログ

どのダイアログにも、**出したプラグインの名前** が表示されます(アプリの画面と見間違えないため)。
結果は、最後の引数に渡したコールバック関数に `result`(`result.ok`、`result.value`)で届きます。
取り消し(Esc・外側クリック・キャンセル)は `value` が `()`(外部プロセスでは null)です。

ダイアログが出ている間、**キー入力は本文に届きません**(入力はダイアログだけが受けます)。
アプリ自身のダイアログ(権限の確認など)やコマンドパレットが出ているときは、それが片づいてから出ます。

### quick_pick

```rhai
quick_pick("開くファイル", ["a.txt", #{ label: "b.txt", description: "メモ", detail: "最終更新 昨日", value: 2 }], "picked");
fn picked(r) { if r.ok && r.value != () { notify(`選択: ${r.value}`); } }

// 複数選択: 選んだ値の配列が届く
quick_pick(#{ title: "削除する", items: ["a", "b", "c"], multiple: true, placeholder: "絞り込み" }, "picked");
```

- 項目は文字列、または `{label, description, detail, value}`。`value` を省くと `label` が返ります。
- 入力で絞り込み(スペース区切りで AND、大文字小文字は無視、`label` `description` `detail` が対象)、↑↓・PageUp/PageDown で選び、Enter で決定します。
- `multiple` は項目をクリックするか **Ctrl+Space**（macOS では **Cmd+Shift+Space**） でチェックし、Enter か OK で決定します。
- 一覧にない値は受け付けず、取り消しになります。

### input_box

```rhai
input_box("名前を入力", "既定の値", "named");
input_box(#{ title: "トークン", prompt: "貼り付けてください", password: true }, "named");
```

- 最初の値は、そのまま打ち直せるように選択された状態です。IME の変換中の Enter は、確定として扱います。
- `password: true` は入力を隠し、**「入力した内容は、プラグイン「…」に渡ります」** と表示します
  (パスワード入力欄はそのプラグインに内容が渡ります。信用できるプラグインにだけ入力してください)。

### confirm

```rhai
confirm("削除しますか?", ["削除", "やめる"], "answered");   // 先頭のボタンが主な操作
fn answered(r) { if r.value == "削除" { ... } }
```

- 出た直後の約 0.4 秒は、Enter やクリックを受け付けません(打っていた途中の誤操作を防ぐため)。
- ボタンを省くと「OK」と「キャンセル」になります。

### 止める手段

同じプラグインが 30 秒のうちに 3 回以上ダイアログを出すと、ダイアログの下に
**「このプラグインを無効にする(ダイアログを止めます)」** が出ます。ダイアログを出し続けるプラグインに閉じ込められません。

---

## 5. ステータスバー

```rhai
set_status("ビルド: 成功");                                   // 区画 1 つ
set_status("build", "ビルド: 成功");                          // id を付けると複数の区画を出せる
set_status(#{ id: "build", text: "ビルド: 成功", tooltip: "押すと再ビルド", command: "rebuild" });
```

- `text` が空だと、その区画を消します。表示は 60 文字までです。
- `command` を付けると、押したときにそのコマンドを実行します(なければ拡張機能の画面を開きます)。
- 吹き出しには、`tooltip` とプラグインの ID が出ます。

---

## 6. メニュー

```toml
[[contributes.menus]]
location = "editor/context"      # エディターの右クリック
command = "format"
title = "整形する"                 # 省略するとコマンドの title
selection = true                 # 選択があるときだけ(エディター)
extensions = ["md", "txt"]       # この拡張子のファイルだけ(省略ですべて)
resource = "any"                 # "any"(既定) "file" "folder"(エクスプローラー向け)
```

`location` は 3 種類です。

| location | どこに出るか |
| --- | --- |
| `editor/context` | エディターの右クリックメニュー |
| `explorer/context` | エクスプローラーのファイル・フォルダーの右クリックメニュー |
| `editor/title` | エディターのタブの右側のボタン(文字のボタン。最大 4 つ) |

コマンドには引数として `{ "path": "C:\\...\\a.md", "isDir": false }`(対象のパス)が渡ります。
エディターのメニューでは、開いているファイルのパスです(保存前のファイルは `path` が null)。

---

## 7. 設定(`[[settings]]`)

```toml
[[settings]]
key = "level"
type = "number"      # boolean number string text(複数行) select
title = "レベル"
description = "1〜5 で指定します"
default = 3
min = 1
max = 5
# select は options = ["a", "b"]
```

設定画面の「プラグイン」に、プラグインごとの見出しで出ます(拡張機能のカードの「設定」からも開けます)。
文字や数値は、入力が止まってから(約 0.6 秒後、またはウィンドウを閉じるとき)保存して、`on_config({key, value})` で知らせます。
範囲外や型の違う値は保存しません。値の読み出しは `get_setting("level")`(外部プロセスは `config.get`)です。

---

## 8. 本文の飾りと指摘

`set_decorations(items)`(表示中のファイル)、`set_decorations(path, items)`(そのファイル)で、本文に印を付けます。空の配列で消えます。
**行と列は 1 始まり**(列は文字数で数えます。全角も 1 文字)です。

```rhai
set_decorations([
    #{ line: 3, col: 5, end_col: 12, kind: "highlight", color: "warning", hover: "ここを確認" },
    #{ line: 7, kind: "line", color: "#4466aa" },
    #{ line: 9, kind: "gutter", color: "error", hover: "ブックマーク" },
    #{ line: 10, kind: "after", text: "  ← 後で直す", color: "dim" },
]);
```

| `kind` | 描かれ方 |
| --- | --- |
| `highlight`(既定) | 範囲の背景を塗る |
| `underline` | 範囲の下線 |
| `line` | 行全体の背景(右端の目印にも出る) |
| `gutter` | 行番号の横の丸い印(右端の目印にも出る) |
| `after` | 行末に `text` を薄く表示(1 行目だけ、200 文字まで) |

- `end_line` `end_col` を省くと、同じ行の行末まで(`col` も省くと行全体)です。範囲が本文の外なら丸めます。
- `color`: `"#RRGGBB"` かテーマの色の名前(`error` `warning` `info` `success` `accent` など)。
- `hover`: その場所にポインターを置くと吹き出しで出ます(同じ場所の複数の飾りは重ねて、最大 5 つ)。
- 描くのは画面に見えている範囲だけなので、数千個の飾りでも軽く動きます。

`set_diagnostics(items)` は **「問題」パネルに出る指摘** です。
`{ line, col, end_line, end_col, severity: "error"|"warning"|"info"|"hint", message }`。
言語サーバーの診断と同じように本文に波線で出て、「問題」パネル・ステータスバーのエラー数/警告数にも数えられます
(出どころの欄にはプラグインの名前が出ます)。クリックでその位置へ移動します。

---

## 9. 拡張機能の画面(カード)

サイドバーの「拡張機能」には、プラグインがカードで並びます(名前・作者・バージョン・説明・権限・コマンドのボタン・
`set_panel` の内容・「設定」「ソースを開く」)。

- 権限を要するプラグインは、許可の状態と「権限を確認」「許可を取り消す」が出ます。**許可は利用者が確認画面で押したときだけ** です。
- プラグインは、承認されるまで(あるいは取り消されると)コードを実行しません。`set_panel` や画面は、
  承認が済むまで空のまま「権限の承認を待っています」と表示されます。
- 外部プロセスのプラグインが途中で終了したときは、その理由がカードに赤字で出ます。

---

## 10. 作るときの注意

- 画面を作り直すたびに全体を渡して構いません(差し替え)。部品の `id` を変えなければ、入力中の値は残ります。
- `id` は画面の中で重複させないでください(同じ `id` が複数あると、値や選択が共有されます)。
- 重い処理は画面の更新に直接書かず、非同期の API(`process.exec` など)に渡して、完了のコールバックで `set_view` してください。
- 画面の更新を毎秒何十回も行うのは避けてください(おおよそ 1 フレームに 1 回までが目安です)。
