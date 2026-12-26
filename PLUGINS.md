# RustCode プラグインの作り方

RustCode は、再コンパイルなしで機能を追加できるプラグインに対応しています。プラグインは **1 つのフォルダー**で、中に定義ファイル `plugin.toml` と、処理を書いたプログラムを置きます。

- 書き方は 2 通りです。**どちらの方式でも、使える機能と権限の仕組みは同じです。**

| 方式 | `plugin.toml` の `runtime` | 特徴 |
|---|---|---|
| **Rhai スクリプト**(既定) | `"rhai"` | [Rhai](https://rhai.rs/book/) で書く。サンドボックスの中で動くので配りやすい。権限のないプラグインは、確認なしで動く |
| **外部プロセス** | `"process"` | Python・JavaScript・Go・Rust・PowerShell など **どの言語でも**。標準入出力で JSON-RPC をやり取りする。`process` の許可が必要 |

- 本文の編集、画面(サイドバー・パネル・ダイアログ・ステータスバー・メニュー)、本文の飾りと指摘、入力候補、言語・テーマ・スニペットの追加は **権限なし** で使えます。
- フォルダー内のファイルの読み書き(`workspace.read` / `workspace.write`)、PC 内のファイル(`fs`)、外部プログラムの実行(`process`)、通信(`network`)、クリップボード(`clipboard`)は、**利用者がアプリの確認画面で許可したときだけ** 使えます。
- この文書は全体の入口です。細かい仕様は次の文書にもあります。

| 文書 | 内容 |
|---|---|
| [docs/plugins-ui.md](docs/plugins-ui.md) | 画面の部品・ダイアログ・メニュー・設定・本文の飾りの、くわしい形と上限 |
| [docs/plugins-process.md](docs/plugins-process.md) | 外部プロセス型の通信の決まり(JSON-RPC)と、ほかの言語で書く方法 |
| [docs/official-plugins.md](docs/official-plugins.md) | 公式言語パック・将来の公式実行型プラグインの配布と更新の仕様 |

```
plugins/
├─ my-plugin/
│  ├─ plugin.toml   … 名前、コマンド、権限、設定、貢献するものの定義
│  ├─ main.rhai     … 処理(外部プロセス型なら main.py や main.js)
│  └─ lib/util.rhai … import "lib/util" で読み込める部品(Rhai のみ。複数ファイルに分けられる)
```

## 目次

1. [クイックスタート](#1-クイックスタート)
2. [plugin.toml](#2-plugintoml)
3. [権限](#3-権限)
4. [イベント](#4-イベント)
5. [API の一覧(Rhai)](#5-api-の一覧rhai)
6. [非同期の処理(コールバック)](#6-非同期の処理コールバック)
7. [画面を作る](#7-画面を作る)
8. [外部プロセス型(Python・JavaScript ほか)](#8-外部プロセス型pythonjavascript-ほか)
9. [API の対応表(Rhai / JSON-RPC / SDK)](#9-api-の対応表rhai--json-rpc--sdk)
10. [同梱のサンプル](#10-同梱のサンプル)
11. [デバッグと困ったとき](#11-デバッグと困ったとき)
12. [Rhai の書き方の注意](#12-rhai-の書き方の注意)
13. [制限](#13-制限)
14. [Language packs / 言語パック](#14-language-packs--言語パック)

---

## 1. クイックスタート

### ひな形から始める

1. サイドバーの「拡張機能」(Ctrl+Shift+X)で「新規作成」を押し、名前(半角英小文字・数字・`-`・`_`)とひな形の種類を選びます。

| ひな形 | 中身 | 権限 |
|---|---|---|
| コマンド | Rhai の `main.rhai` と、あいさつを挿入するコマンド | なし |
| 画面 | サイドバーの画面とメニュー | なし |
| Python | `main.py` と SDK(`rustcode.py`) | `process` |
| JavaScript | `main.js` と SDK(`rustcode.js`) | `process` |
| テーマ | 配色テーマだけ(コードなし) | なし |
| 言語 | 言語・スニペットだけ(コードなし) | なし |

2. ひな形の中心のファイル(`main.rhai` など)が開くので、編集して保存します。
3. 「プラグイン: 再読み込み」(コマンドパレット、Ctrl+Shift+P)で反映します。
4. コマンドパレットから、追加したコマンドを実行します。

権限を使うプラグイン(Python・JavaScript のひな形も含みます)は、**作っただけでは動きません**。確認の画面で内容を確かめて「許可する」を押したときだけ動きます。ひな形も同梱のサンプルも、自動では許可しません。
ほかの人のプラグインは「フォルダーからインストール」で `plugin.toml` のあるフォルダーを選びます(同じ確認が出ます)。不要なプラグインは、拡張機能の一覧のチェックを外すと無効になり、コードは実行されません。

### 最初の例(Rhai、権限なし)

`plugins/hello/plugin.toml`

```toml
id = "hello"
name = "あいさつ"
version = "1.0.0"
description = "選択した名前にあいさつします"
author = "あなたの名前"

[[commands]]
id = "greet"
title = "あいさつ: 選択中の名前にあいさつする"
keybinding = "Ctrl+Alt+G"
function = "greet"
```

`plugins/hello/main.rhai`

```rhai
fn greet() {
    let name = selection();
    if name == "" {
        notify("名前を選択してから実行してください");
        return;
    }
    replace_selection(`こんにちは、${name}さん`);
}
```

「世界」を選択して Ctrl+Alt+G を押すと、「こんにちは、世界さん」に置き換わります。

### 次の例(権限あり: フォルダー内の TODO を一覧にする)

`plugin.toml`

```toml
id = "todo-find"
name = "TODO 検索"
permissions = ["workspace.read"]

[[commands]]
id = "scan"
title = "TODO 検索: フォルダー全体を調べる"

[[commands]]
id = "jump"
title = "TODO 検索: 移動"
hidden = true
```

`main.rhai`

```rhai
fn scan() {
    set_status("検索中…");
    workspace_search("TODO|FIXME", #{ regex: true, limit: 200 }, "done");
}

fn done(r) {
    set_status("");
    if !r.ok { notify(r.error); return; }
    let widgets = [#{ type: "button", text: "再検索", command: "scan" }];
    for hit in r.value {
        widgets.push(#{ type: "button", text: `${hit.path}:${hit.line}  ${hit.text}`,
                        command: "jump", arg: #{ path: hit.path, line: hit.line } });
    }
    set_panel(widgets);
}

fn jump() {
    let a = command_arg();
    if a != () { open_file(a.path); goto(a.line, 1); }
}
```

ポイント: 時間のかかる処理(`workspace_search`)は **待たずに** 戻り、結果は最後の引数に書いた関数名(`"done"`)で受け取ります。ボタンの `command` に短いコマンド ID を書くと、押したときにそのコマンドが動き、`arg` は `command_arg()` で受け取れます。

---

## 2. plugin.toml

| キー | 必須 | 説明 |
|---|---|---|
| `id` | ○ | プラグインの識別子。半角英小文字・数字・`-`・`_` で 64 文字まで。ほかのプラグインと重複できません。 |
| `name` | ○ | 一覧に表示する名前 |
| `version` `description` `author` | | バージョン、説明、作者 |
| `main` | | スクリプトのファイル名(省略時 `main.rhai`)。フォルダー内の相対パスのみ。 |
| `runtime` | | `"rhai"`(既定)か `"process"` |
| `command` | process のとき必須 | 起動するプログラムと引数。例: `["python", "main.py"]`。`/` か `\` を含む先頭の要素はプラグインのフォルダー基準、含まなければ PATH から探します(プラグインのフォルダーや今のフォルダーに同名のファイルがあっても拾いません)。 |
| `permissions` | | 必要な権限の配列(次の章)。例: `["workspace.read", "network"]`。`runtime = "process"` には `"process"` が必要です。 |

書き間違いに気づけるよう、知らないキーがあると読み込みエラーになります。**今までの plugin.toml は、書き換えずにそのまま動きます。**

### `[[commands]]`(コマンド。上限 64)

`[[contributes.commands]]` と書いても同じです。

| キー | 必須 | 説明 |
|---|---|---|
| `id` | ○ | プラグイン内で一意な半角英数字・`-`・`_`。全体では `plugin.<プラグインID>.<コマンドID>` になります。 |
| `title` | ○ | コマンドパレットに表示する名前 |
| `function` | | 実行する Rhai の関数名(**引数なし**の関数)。省略すると `id` の `-` を `_` にした名前。外部プロセス型では通知されるだけで、コマンドは `id` で見分けます。 |
| `keybinding` | | `"Ctrl+Alt+G"` や `"F6"` の形式。Ctrl か Alt を含むか、ファンクションキーである必要があります。組み込みの操作やほかのプラグインと重複するもの、文章の編集に使うキー(Ctrl+C / X / V / A / Z / Y、Ctrl や Ctrl+Shift と矢印・Home・End・PageUp・PageDown・Backspace・Delete・Enter・Tab の組み合わせ)、検索のキー、Alt+F4 は無視されます(出力パネルに理由が出ます)。 |
| `hidden` | | `true` にするとコマンドパレットに出しません(ボタンやメニュー専用)。 |

> 関数の名前は、組み込みの関数(`json_pretty` `notify` など)と同じにしないでください。引数の数が違っても紛らわしく、取り違えの元です。`function = "json_pretty_cmd"` のように別の名前にします。

### `[[settings]]`(設定。設定画面に出ます)

```toml
[[settings]]
key = "level"
type = "number"          # boolean number string text select
title = "レベル"
description = "1〜5 で指定します"
default = 3
min = 1
max = 5
# select は options = ["a", "b"]
```

スクリプトからは `get_setting("level")` で読みます。変わると `on_config(e)`(`e.key` `e.value`)が呼ばれます。範囲外や型の違う値は保存されません。

### `[[themes]]`(配色テーマ)

| キー | 必須 | 説明 |
|---|---|---|
| `name` | ○ | テーマ名(組み込みテーマと同じ名前は使えません) |
| `base` | | 指定しない色を引き継ぐ組み込みテーマ: `Dark Modern` `Dark+` `One Dark` `Dracula` `Nord` `Tokyo Night` `Light Modern` `Light+` `Solarized Light` |
| `dark` | | 暗いテーマなら `true`。省略時は `base` に合わせます。 |
| `syntax` | | コードの色分け。`base16-ocean.dark` `base16-eighties.dark` `base16-mocha.dark` `base16-ocean.light` `InspiredGitHub` `GitHub` `Solarized (dark)` `Solarized (light)` `OneHalfDark` `OneHalfLight` `TwoDark` `Dracula` `Nord` `Monokai Extended` `gruvbox-dark` `gruvbox-light` `Catppuccin Latte` `Catppuccin Frappe` `Catppuccin Macchiato` `Catppuccin Mocha` `Coldark-Cold` `Coldark-Dark` `zenburn` |
| 色 | | `"#RRGGBB"`(または `"#RRGGBBAA"`)。 |

指定できる色の項目:

| 分類 | 項目 |
|---|---|
| 枠 | `title_bar` `title_text` `activity_bar` `activity_fg` `activity_inactive` `side_bar` `side_bar_heading` `editor_bg` `tab_bar` `tab_inactive` `tab_inactive_fg` `tab_active_border` `panel_bg` `status_bar` `status_text` `border` |
| 文字と部品 | `text` `text_dim` `accent` `selection` `hover` `widget_bg` `widget_border` `focus_border` `popup_bg` `button_bg` `button_fg` `badge_bg` `badge_fg` |
| 状態 | `git_added` `git_modified` `git_deleted` `git_untracked` `git_conflict` `error` `warning` `info` |
| エディター | `line_highlight` `line_number` `line_number_active` `indent_guide` `indent_guide_active` `whitespace` `bracket_match` `find_match` `find_match_current` |

テーマだけのプラグインは `main.rhai` を省略できます。`[[contributes.themes]]` と書いても同じです。

```toml
id = "deep-ocean"
name = "Deep Ocean テーマ"

[[themes]]
name = "Deep Ocean"
dark = true
editor_bg = "#0b0e14"
accent = "#59c2ff"
```

### `[contributes]`(画面・メニュー・スニペット・言語・キー)

| 項目 | 内容 |
|---|---|
| `[[contributes.views]]` | サイドバーや下部パネルに出る画面。`id` `title` `icon` `location`(`sidebar` / `panel`)。→ 7 章 |
| `[[contributes.menus]]` | 右クリックメニューやタブのボタンにコマンドを追加。`location` `command` `title` `extensions` `selection` `resource`。→ 7 章 |
| `[[contributes.snippets]]` | 入力候補に出るスニペット(下記) |
| `[[contributes.languages]]` | 新しい言語(下記) |
| `[[contributes.translations]]` | 表示言語の言語パック(14 章)。`language` `name` `file`。コードを実行しないので権限も承認も要りません |
| `[[contributes.keybindings]]` | コマンドにキーを割り当てる。`command`(コマンドの `id`)と `key` |

#### スニペット

```toml
[[contributes.snippets]]
language = "md"            # 拡張子(".md" でも可)。"*" はすべて
prefix = "todo"            # 入力候補に出る名前
body = "- [ ] ${内容}$0"    # $0 はキャレット、${名前} は選択される場所、\t は字下げ 1 段
description = "TODO の行"   # 候補の右に短く出る
```

打ち始めると、本文の単語・組み込みの候補と一緒に入力候補に出ます(Ctrl+Space（macOS では Cmd+Shift+Space） でも出せます)。

#### 言語

```toml
[[contributes.languages]]
id = "mylang"
name = "My Lang"
extensions = ["ml", ".mlx"]     # 拡張子(先頭の "." は省略可)
filenames = ["MyLangfile"]      # 拡張子のないファイル名(大文字小文字は区別しません)
syntax = "Rust"                 # 色分けを借りる既存の言語(名前か拡張子)。省略すると下のキーワードなどから作ります
line_comment = "#"              # Ctrl+/ で使う行コメント
block_comment = ["(*", "*)"]    # [開き, 閉じ]
keywords = ["let", "fun"]       # 色を付ける語(入力候補にも出ます)
icon = "rust"                    # アイコン。組み込みの名前か、バッジに入れる 3 文字まで(省略すると名前の頭文字)
color = "#8a63d2"               # バッジの色(#rrggbb。省略すると名前から決まります)
```

- `syntax` を省略すると、`keywords`・コメント・文字列(`"…"` と `'…'`)・数字から色分けを作ります。
- コメントの記号は 16 文字までで、空白を含められません。
- `icon` と `color` は、エクスプローラー・タブ・ステータスバー・言語の選択・拡張機能の一覧に出る絵を決めます。`icon` に組み込みの名前(`rust`、`python`、`javascript`、`typescript`、`json`、`markdown`、`html`、`css`、`c`、`cpp`、`csharp`、`java`、`kotlin`、`go`、`ruby`、`php`、`swift`、`lua`、`shell`、`sql`、`xml`、`docker`、`text` など)を書けばその言語の絵に、`"ML"` のような短い文字を書けばその文字の角丸バッジになります。どちらも省略すると、名前の頭文字のバッジです。明るい配色・暗い配色のどちらでも読めるように、色は自動で調整されます。
- 言語を足したプラグインを有効にする・再読み込みする・許可する、のどれかをすると、**すでに開いているファイルにも** その場で反映されます。

---

## 3. 権限

ファイル・外部プログラム・ネットワーク・クリップボードを使うプラグインは、`plugin.toml` で権限を宣言します。

```toml
permissions = ["workspace.read", "network"]
```

| 権限 | できること |
|---|---|
| `workspace.read` | 開いているフォルダー内のファイルを読む・探す・検索する |
| `workspace.write` | 開いているフォルダー内のファイルを作成・変更・移動・削除する |
| `fs` | PC 内の、利用者がアクセスできるすべてのファイルを操作する(`C:\…` や `/…` などの絶対パス) |
| `process` | 外部プログラムを実行する。**利用者ができることは何でもできます**。外部プロセス型の起動にも必要 |
| `network` | HTTP / HTTPS の通信(開いているファイルの内容を外へ送ることもできます) |
| `clipboard` | クリップボードの読み書き(コピーしたパスワードを読めます) |

**許可の仕組み**

- 権限を宣言したプラグインは、利用者が **アプリの確認画面** で許可するまでコードを実行しません(テーマ・スニペット・言語・メニューなどの定義だけは読み込まれます)。確認画面には、権限ごとに「許可すると何ができるか」が表示されます(言語パックによる偽装を防ぐため、安全に関わる確認画面の文言は常に英語で表示されます)。「許可する」は、誤操作を防ぐため表示から少し待たないと押せません。
- 許可は、RustCode の設定フォルダーに、プラグインのフォルダーの **外** で保存されます。プラグインは自分の許可を書き換えられません。
- **権限の組み合わせ、実行形式(`runtime`)、起動するコマンド(`command`)、フォルダー名のどれかが変わると、もう一度確認します。** 同じ ID の別のフォルダーは、許可を引き継ぎません(先に読み込まれたほうが ID を取り、後のものは「ID の重複」で動きません)。**ただし許可が結び付くのはこの設定だけで、スクリプト・ライブラリ・`command` が指す実行ファイルの中身(`python main.py` の `main.py` など)が変わっても確認し直しません。** プラグインのフォルダーを書き換えられる人は、許可済みのプラグインの動きも変えられます。信頼できる作者のプラグインだけを許可してください。
- 確認画面の名前・作者・説明は、改行・制御文字・見えない文字・文字の向きを変える文字を空白にして、長いものは切り詰めて出します(名前 80 文字・作者 80 文字・説明 400 文字。コマンドの `title` などの一覧に出る文字も同様)。起動するコマンドは、1 つずつ区切りが分かる形で、見えない文字や改行を `\u{…}` のように見える形にして **全部** 出します。
- **確認画面を開けるのは、利用者の操作だけです**(コマンドパレット・キー・メニューでそのプラグインのコマンドを実行する、拡張機能の画面の「権限を確認」、インストール、有効化、再読み込み)。別のプラグインが `run_command` で承認待ちのプラグインを呼んでも、確認画面は開かず、通知が出るだけです(断ったあとに出し直されて、押し間違いを待たれないようにするため)。
- 許可は、拡張機能の画面の「許可を取り消す」でいつでも取り消せます(すぐに止まります。外部プロセスも終了します)。
- プラグインのフォルダーを消すと(エクスプローラーなど、アプリを通さない方法でも)、次に読み込むとき、その許可も消えます。同じフォルダー名・同じ宣言の別のプラグインが、前の許可を使って確認なしで動くことはありません(プラグインの一覧を読めなかったときは、許可を残します)。
- 権限のないプラグインは、これまでどおり確認なしで動きます。
- 権限が足りない関数を呼ぶと、エラー(「この操作には ○○ 権限が必要です」)になります。ほかのプラグインのコマンドを `run_command` で呼んで、足りない権限を借りることもできません。

**どの権限があっても守られるもの**

ホストの関数(`workspace_write` `fs_write` など)で、次の場所は変更できません。リンクやジャンクション、大文字小文字、8.3 形式の短い名前を使っても同じです。

- RustCode の設定フォルダー(権限の許可や、信頼するフォルダーの設定がある場所)。**読むこともできません**(`workspace_read` `fs_read` と全文検索の対象外。ほかのプラグインの保存領域や、API キーなどを入れた設定の値があるため。開いているフォルダーがこのフォルダーを含んでいても同じです)
- ほかのプラグインのフォルダー(自分のフォルダーは書けます)。リンクの先で別のプラグインのフォルダーが自分のフォルダーの中にある場合も、いちばん内側のフォルダーの持ち主だけが書けます
- RustCode 自身の実行ファイル(`.exe`)と、それがあるフォルダーとアプリのフォルダー直下の起動用のファイル(`.exe` `.dll` `.bat` `.cmd` `.ps1` `.lnk` など。置き換えられると、次の起動で動いてしまうため)
- `.git` フォルダーの中(git のフックを置くと、利用者の操作でプログラムが動いてしまうため)
- ネットワークやデバイスのパス(`\\サーバー\…` など。ネットワークは `network` の対象です。`NUL` `COM1` `CON` などのデバイスの名前も使えません)と、開いているフォルダーとは別の **ネットワークドライブ**(つながらないドライブを調べると、RustCode 全体が何十秒も止まるため。`editor` の `open_file` も同じです)

ハードリンクは判定できません。ただし、プラグインのホスト関数にはハードリンクを作る機能がないので、作れるのは `process` を許可したプラグインだけです。

> **正直な注意**
> `process` を許可したプラグイン(と、外部プロセス型のプラグイン全体)は、RustCode の外で普通のプログラムとして動くので、**あなたのアカウントでできることを何でもできます**。上の保護も、他の権限の区別も意味がなくなります。`fs` も、自動起動への登録などを通じて、実質的にプログラムの実行と同じことができます。許可する前に、作者と内容を確かめてください。`process` のプラグインが、タスクスケジューラや OS の常駐仕組みなどを通じて独立に起動させたプログラムは、RustCode が止める対象の外になります。

**開いているフォルダーが、起動するプログラムを左右しないための対策(`process`)**

外部プログラムは、開いているフォルダーを作業フォルダーにして動くことがあります(`process_exec` の既定)。信頼していないフォルダー(リポジトリごとダウンロードしたものなど)に、プログラムを乗っ取る仕掛けが入っていることがあるので、次のようにしています。

- プログラム名だけの指定は PATH から探します。作業フォルダーや開いているフォルダーにある同名のファイルは起動しません(`git` や `python` を、フォルダーの中の偽物に差し替えられません)。
- 名前だけの指定で PATH を探すとき、`\\サーバー\共有` や、ネットワークドライブの項目は調べません(つながらないと、RustCode 全体が何十秒も止まるため)。「D:tool」のようなドライブ名つきの名前は、その場所の「今のフォルダー」を指すので使いません。作業フォルダー(`cwd`)とプログラムの場所に、ネットワークの場所は指定できません(開いているフォルダー自体がネットワークの場所なら、その中だけは使えます)。外部プロセス型の `command` も同じです。つながらない場所の起動は、ほかのプログラムの起動まで長く待たせるためです。
- 起動したプログラムには `NoDefaultCurrentDirectoryInExePath=1` を付けます。`cmd.exe` や `.bat` が、作業フォルダーの実行ファイルを先に見つけて起動することがなくなります。
- **開いているフォルダーを信頼していない間は**、`process_exec` / `process_spawn` で起動したプログラムに、環境変数で git の設定(`core.fsmonitor=false`、`core.hooksPath=/dev/null`、`safe.bareRepository=explicit`)を付けます。環境変数の設定はリポジトリの `.git/config` より優先されるので、リポジトリの設定に書かれたプログラムが `git status` などで動くことはありません。`cmd /C git …` や `npm` の中から起動した git にも効きます(代わりに、そのあいだ git のフックは動きません)。フォルダーを信頼する(「フォルダー: このフォルダーを信頼する」)と付けなくなります。外部プロセス型のプラグイン本体は、信頼にかかわらず、常にこの設定で起動します。
- **防げないもの**: git の `core.sshCommand` や `credential.helper`、diff / merge のドライバー、`make` や `npm` のスクリプト、`python -c` / `python -m` が作業フォルダーの `.py` を読む動き、DLL の読み込みなどは、開いているフォルダーの内容に従います。信頼していないフォルダーで `process` のプラグインを使うときは、プラグインが何を実行するかを確かめてください。

---

## 4. イベント

次の名前の関数を定義すると、自動で呼ばれます(定義ファイルへの記述は不要です)。**引数なし**でも、**引数 1 つ**(内容のマップ)でも定義できます。外部プロセス型は、`initialize` の返事で受け取りたいイベント名を答えます(8 章)。

| 関数 | 呼ばれるとき | 内容 |
|---|---|---|
| `on_startup()` | 起動時と、プラグインの再読み込み・許可の直後。 | なし |
| `on_open()` | ファイルを新しく開いたとき | なし |
| `on_save()` | ファイルを保存したあと(表示中のタブを保存したときだけ)。ここで本文を変更すると未保存の状態になります。無限ループを防ぐため、この中では `run_command` で `file.save` やプラグインのコマンドは実行できません。 | なし |
| `on_change()` | 編集・カーソル移動・タブの切り替えのあと(まとめて呼ばれます)。軽い処理にしてください。3 回続けてエラーになると、再読み込みするまで呼ばれません。 | なし |
| `on_close(e)` | ファイルを閉じたとき | `e.path` |
| `on_active_editor(e)` | 表示中のファイルが切り替わったとき | `e.path` |
| `on_config(e)` | このプラグインの設定が変わったとき | `e.key` `e.value` |
| `on_workspace(e)` | 開いているフォルダーが変わったとき | `e.path` |
| `on_ui(e)` | `command` のない画面の部品を操作したとき | `e.view` `e.widget` `e.kind` `e.value` … → 7 章 |

---

## 5. API の一覧(Rhai)

行と列は **1 始まり**で、列は**文字数**です(日本語も 1 文字と数えます)。改行は常に `\n` です。`★` を付けた関数は **権限が必要** です。外部プロセス型の同じ機能の名前は [9 章の対応表](#9-api-の対応表rhai--json-rpc--sdk) にあります。

### エディターの内容を読む

| 関数 | 戻り値 |
|---|---|
| `get_text()` | 本文全体 |
| `selection()` | 選択中の文字列(なければ `""`) |
| `cursor_line()` / `cursor_col()` | カーソルの行・列 |
| `file_path()` / `file_name()` | 表示中のファイルのフルパス(未保存は `""`)・ファイル名 |
| `language()` | 言語名(分からなければ `""`) |
| `workspace_root()` | 開いているフォルダー(なければ `""`) |
| `editor_state()` | 上のものをまとめたマップ `#{ path, name, language, line, col, selection, text, workspace }` |

### エディターを操作する

| 関数 | 動作 |
|---|---|
| `set_text(s)` | 本文全体を置き換える |
| `replace_selection(s)` / `insert(s)` | 選択範囲を置き換える(選択がなければカーソル位置に挿入) |
| `set_text(s, path)` / `replace_selection(s, path)` | 表示中のファイルが `path` のときだけ編集する(非同期の結果で使うと、途中でタブが変わっても別のファイルを壊しません。違えばエラー) |
| `goto(line, col)` | カーソルを移動してその行を表示する |
| `open_file(path)` | ファイルを開く。相対パスは開いているフォルダーが基準。フォルダー外は `fs` 権限が必要です。 |
| `new_document(text)` / `new_document(text, language)` | 内容を持つ **名前のない新しいタブ** を開く(結果の表示用)。`language` は `"json"` `"diff"` `"rust"` `"md"` のような名前か拡張子。8 MB まで |
| `run_command(id)` / `run_command(id, arg)` | コマンドを実行する。自分のコマンドは `id` だけで指定できます(`arg` はそのコマンドの `command_arg()` で読めます)。組み込みは `file.new` `file.save` `view.toggleSidebar` `view.toggleTerminal` など。`file.new`・`new_document`・プラグインコマンドは、1 回の呼び出しで 2 回までです。連鎖は 4 段・5 秒までです。 |
| `notify(msg)` | 右下に通知を出す(500 文字・10 行まで) |
| `set_decorations(items)` / `set_decorations(path, items)` | 本文に色・下線・印・行末の文字を付ける(空の配列で消す)。→ 7 章 |
| `set_diagnostics(items)` / `set_diagnostics(path, items)` | 「問題」パネルと波線に出す指摘(空の配列で消す) |
| `set_completions(language, items)` | 入力候補を登録する。`language` は拡張子か `"*"`。`items` は `#{ label, insert, detail }` か文字列。空の配列で消す |

- 同じ呼び出しの中では、編集の結果がすぐに `get_text()` や `selection()` に反映されます。
- エディターへの反映は、関数が終わったあとにまとめて行われます。**関数がエラーになった場合、編集や通知は適用されません。**
- `open_file` や `new_document` や、ファイルが切り替わる可能性のある `run_command` のあとは、本文を編集できません(`goto` は使えます)。
- 設定フォルダーや、ほかのプラグインのフォルダーにあるファイルが表示中のときは、本文を書き換えられません。
- **`run_command("file.save")` は、ディスクのファイルを書き換える操作なので、書き込みの権限が要ります**(表示中のファイルが開いているフォルダーの中なら `workspace.write`、外なら `fs`)。権限のないプラグインは、本文を書き換えられても、保存はできません(保存は利用者が行います)。同じ呼び出しで `open_file` したあとの `file.save` も、書き込みの権限が要ります。
- **プラグインが `open_file` で新しく開いたタブは、`workspace.write`(か `fs`)がないと、本文を書き換えられません。** 開いてから `on_open` で書き換えて、自動保存などでディスクに書かせる、という道をふさぐためです。利用者が開いたファイルの本文は、これまでどおり権限なしで書き換えられます(整形のプラグインなど)。**自動保存を有効にしていると、その書き換えも保存されます。**
- **プラグインが `open_file` で新しく開いたタブの本文と選択範囲は、`workspace.read`(か `fs`)がないと読めません**(`get_text()` `selection()` `editor_state()` は空になります)。権限なしで、フォルダー内のどのファイルでも読める道になるのを防ぐためです。利用者が開いたファイルは、これまでどおり、どのプラグインも読めます。

### 表示と状態

| 関数 | 動作 |
|---|---|
| `set_status(text)` / `set_status(id, text)` / `set_status(#{ id, text, tooltip, command })` | ステータスバーの区画(`id` ごとに 1 つ。`text` が `""` で消す。最大 8 区画)。`command` を付けると押したときにそのコマンドが動く |
| `set_panel(widgets)` | 拡張機能のカードにパネルを出す |
| `set_view(view, widgets)` / `show_view(view)` | `[[contributes.views]]` の画面の内容を決める・開く |
| `view_values(view)` / `panel_values()` | 画面・パネルの入力欄などの現在の値 `#{ 部品の id: 値 }` |
| `quick_pick(items, cb)` `quick_pick(title, items, cb)` `quick_pick(#{ title, placeholder, items, multiple }, cb)` | 選択のダイアログ(結果は `cb` の `result.value`。非同期) |
| `input_box(prompt, cb)` `input_box(prompt, value, cb)` `input_box(#{ title, prompt, value, placeholder, password }, cb)` | 文字の入力(非同期) |
| `confirm(message, cb)` `confirm(message, buttons, cb)` `confirm(#{ title, message, buttons }, cb)` | 確認(押したボタンの文字列が届く。非同期) |
| `log(msg)` / `print(x)` / `debug(x)` | 下部パネル「出力」に記録 |
| `get_setting(key)` | `[[settings]]` の現在の値 |
| `store_value(key, value)` / `load_value(key)` | メモリに値を保存・読み出す(`()` を保存すると削除)。**アプリを終了すると消えます**。キーは 256 個、合計 32 MB、入れ子は 32 段まで。関数は保存できません。 |
| `storage_set(key, value)` / `storage_get(key)` / `storage_remove(key)` / `storage_keys()` | **アプリを終了しても残る** 保存領域(プラグインごと。1,000 キー・合計 5 MB・入れ子 32 段まで。JSON で表せる値) |
| `command_arg()` | ボタンなどから渡された `arg`。それ以外から実行されたときは `()` |

### フォルダー内のファイル(`workspace.read` / `workspace.write`)★

パスは、開いているフォルダーからの相対パス(`/` 区切り)です。フォルダーの外を指すもの(`..` や絶対パス、リンクやジャンクションの行き先)は **エラー** になります(`workspace_stat` でも同じです)。文字コードは UTF-8 / BOM 付き / Shift_JIS を自動で判別し、既存のファイルへ書くときは、その文字コードと改行を保ちます(Shift_JIS で表せない文字を含むと、書き込まずに失敗します)。16 MB を超えるファイルや、テキストでないファイルは読めません(エラー)。

| 関数 | 権限 | 動作 |
|---|---|---|
| `workspace_read(path)` | read | ファイルの内容(改行は `\n`) |
| `workspace_stat(path)` | read | `#{ exists, isFile, isDir, size, modifiedMs }` |
| `workspace_list(path, cb)` / `workspace_list(path, recursive, cb)` | read | 一覧。要素は `#{ name, path, isDir, size }`(非同期)。再帰は `.gitignore` の対象と `.git` を除きます |
| `workspace_find(pattern, cb)` / `workspace_find(pattern, limit, cb)` | read | glob に合うファイルのパスの配列(非同期)。`.gitignore` の書き方で、`*.rs` はどのフォルダーの `.rs` にも合い、`/*.rs` は直下だけ |
| `workspace_search(query, cb)` / `workspace_search(query, options, cb)` | read | 全文検索(非同期)。`options`: `#{ regex: true, case_sensitive: true, include: "**/*.rs", limit: 100 }`。要素は `#{ path, line, col, endCol, text }` |
| `workspace_write(path, text)` | write | ファイルを作成・上書き(途中のフォルダーも作ります) |
| `workspace_mkdir(path)` | write | フォルダーを作成(入れ子も作ります) |
| `workspace_rename(from, to)` | write | 名前の変更・移動(移動先があれば失敗します。移動先のフォルダーがなければ、先に `workspace_mkdir` で作ります) |
| `workspace_delete(path, cb)` / `workspace_delete(path, permanent, cb)` | write | ごみ箱に移す(`permanent` が `true` なら完全に削除)。非同期 |

ファイルを書き換えると、開いているタブ(保存済みのもの)と、エクスプローラーが自動で読み直されます。

### PC 全体のファイル(`fs`)★

`workspace_*` と同じ形で、パスは `"C:\\Users\\…"` のような **ドライブ名で始まる絶対パス** です(ネットワークのパスは使えません)。

`fs_read(path)` `fs_stat(path)` `fs_list(path, cb)` `fs_write(path, text)` `fs_mkdir(path)` `fs_rename(from, to)` `fs_delete(path, cb)` `fs_delete(path, permanent, cb)`

### 外部プログラム(`process`)★

| 関数 | 動作 |
|---|---|
| `process_exec(command, cb)` / `process_exec(command, options, cb)` | 終了まで実行して、`cb` に `#{ code, stdout, stderr, truncated }` を渡す。`command` は `["プログラム", "引数", …]`。`options`: `#{ cwd: "sub", stdin: "…", timeout_ms: 10000 }`(既定 60 秒)。出力は 8 MB まで。時間切れは `result.ok` が `false` |
| `process_spawn(command, cb)` / `process_spawn(command, options, cb)` | 出力が届くたびに `cb` が呼ばれる。`result.value` は `#{ type: "stdout" / "stderr", data }`、最後に `#{ type: "exit", code }`(`result.done` が `true`) |
| `process_write(task, text)` / `process_close(task)` | `process_spawn` したプロセスの標準入力に送る・閉じる |

- 引数は 1 つずつ別の要素にします(シェルを通さないので、空白や引用符を気にする必要はありません)。`cmd` の機能が必要なら `["cmd", "/C", "…"]` です。
- プログラム名だけ(`"git"` など)は PATH から探します(開いているフォルダーの中のプログラムは起動しません)。`/` か `\` を含む名前は、プラグインのフォルダーが基準です。作業フォルダーの既定は、開いているフォルダーです。
- **プログラムが見つからないなど、起動の前に分かる失敗は、その場でエラー**(`try { … } catch (e) { … }` で受けられます)になります。起動したあとの失敗や時間切れは、コールバックの `result.ok` が `false` になります。終了コードが 0 でないだけなら `result.ok` は `true` で、`result.value.code` で見ます。
- プラグインの停止・再読み込み・アプリの終了・`cancel_task` のときに、起動したプログラムは **子や孫のプロセスまでまとめて終了** します。

### ネットワーク(`network`)★

| 関数 | 動作 |
|---|---|
| `http_get(url, cb)` | GET |
| `http_post(url, body, cb)` | POST(本文は文字列) |
| `http_request(options, cb)` | `options`: `#{ url, method: "PUT", headers: #{ "Authorization": "…" }, body: "…", timeout_ms: 10000 }` |

`cb` の `result.value` は `#{ status, headers, body, truncated }` です。`404` などの HTTP のエラー状態もエラーにはならず、`status` で知らせます。つながらない・時間切れ(既定 30 秒)のときは `result.ok` が `false` になります。`http://` と `https://` だけで、本文は 16 MB までです。応答の文字コードは `Content-Type` の `charset` に従います。

### クリップボード(`clipboard`)★

`clipboard_text()`(文字列を読む)、`set_clipboard(text)`(書く)。

### タイマーと中止

| 関数 | 動作 |
|---|---|
| `after(ms, cb)` | `ms` ミリ秒後に 1 回、`cb` を呼ぶ |
| `every(ms, cb)` | `ms` ミリ秒ごとに `cb` を呼ぶ(100 ミリ秒以上)。`result.value` は何回目か |
| `cancel_task(task)` | 実行中の非同期の処理(タイマー・検索・プロセス・通信)を止める。止めたら `true` |

プラグインを止めたり再読み込みしたりすると、動いている処理はすべて中止されます。1 つのプラグインが同時に持てる処理は 64 個までです。

### 文字列・JSON・正規表現・パス・日時(権限なし)

| 関数 | 戻り値 |
|---|---|
| `now()` / `now(format)` | 現在の日時 `2026-01-31 12:34:56`。`%Y` 年 / `%y` 年下 2 桁 / `%m` 月 / `%d` 日 / `%H` 時 / `%M` 分 / `%S` 秒 / `%a` 曜日(土) / `%A` 曜日(土曜日) / `%%` |
| `join(array, sep)` | 配列を区切り文字でつないだ文字列(`array.join(sep)` とも書けます) |
| `strip(s)` / `trim_start(s)` / `trim_end(s)` | 前後・先頭・末尾の空白を除いた **新しい文字列**(元の文字列は変わりません。12 章の `s.trim()` との違いに注意) |
| `lines(text)` | 行の配列(末尾の改行で空の行は増えません) |
| `repeat_str(s, n)` | `s` を `n` 回つなげる |
| `json_parse(text)` | JSON を値(マップ・配列・文字列・数値…)にする。**マップのキーは並べ替わります**(12 章) |
| `json_stringify(value)` / `json_pretty(value)` | 値を JSON の文字列にする |
| `json_format(text)` / `json_format(text, indent)` / `json_compact(text)` | JSON の **文章を、キーの順番や数の書き方を変えずに** 整える・1 行にする(`indent` は 0〜16、既定 2)。文法が正しくなければ `line N column M` つきのエラー |
| `regex_is_match(text, pattern)` | 一致するか |
| `regex_find_all(text, pattern)` | 一致した部分の配列 |
| `regex_captures(text, pattern)` | 最初の一致の `[全体, グループ1, …]`(なければ `()`) |
| `regex_replace(text, pattern, with)` / `regex_replace_first(…)` | 置換。`with` では `${1}` や `${名前}` でグループを参照 |
| `regex_split(text, pattern)` | 分割した配列 |
| `path_join(a, b)` `path_name(p)` `path_stem(p)` `path_ext(p)` `path_dir(p)` | パス文字列の操作(ファイルには触りません)。`path_ext` は `.` を含みません |

正規表現は Rust の `regex` の書き方で、`(?i)` などが使えます(後読みや後方参照は使えません)。どんなパターンでも、入力の長さに比例する時間で終わります。

このほか、Rhai の標準の文字列・配列の関数(`split` `contains` `starts_with` `index_of` `sub_string` `to_upper` `to_lower` `sort` `map` `filter` `push` `pop` `keys` など)が使えます。

---

## 6. 非同期の処理(コールバック)

時間のかかる処理(検索・外部プログラム・通信・タイマー・ダイアログ)は、**画面を止めないように** 待たずに戻ります。関数の最後の引数に、**結果を受け取る関数の名前(文字列)** を渡します。戻り値は処理の番号(task)で、`cancel_task` に渡せます。

```rhai
fn act() {
    notify("検索します");                       // 先に実行される
    workspace_search("TODO", #{ include: "**/*.rs" }, "found");
}

fn found(result) {
    if !result.ok { notify("失敗: " + result.error); return; }
    notify(`${result.value.len} 件見つかりました`);
}
```

`result` は次のマップです。

| キー | 内容 |
|---|---|
| `task` | 処理の番号 |
| `ok` | 成功したら `true` |
| `value` | 成功したときの値(関数ごとに上の表のとおり)。ダイアログを取り消したときは `()` |
| `error` | 失敗したときの理由(文字列) |
| `done` | これが最後の結果なら `true`(`process_spawn` と `every` は何度も届きます) |

- コールバックは、**書いた関数がスクリプトにないと、処理を始める前にエラー**になります。名前の書き間違いにすぐ気づけます。
- コールバックの中では、ほかの関数と同じことができます(さらに非同期の処理を始めることもできます)。ここからの `run_command("file.save")` は、`on_save` を起こしません。
- コールバックが届くまでに、表示中のファイルが変わっていることがあります。本文を書き換えるときは `set_text(text, path)` を使うと安全です。
- コールバックの実行時間の上限は 0.5 秒です(毎フレームのように届くので、コマンドより短くしています)。重い処理は `after(1, "次の関数")` で何度かに分けてください。0.25 秒より長くかかる(か失敗する)ことが 3 回続くと、そのプラグインの非同期の処理をすべて止めます。
- 呼び出しの間で状態を持ち回るには `store_value` / `load_value`(終了すると消える)か、`storage_set` / `storage_get`(残る)を使います。**関数の外に変数は置けません**(12 章)。

### 複数ファイルに分ける(import)

プラグインのフォルダーの中の `.rhai` ファイルを、`import` で読み込めます。**関数の中**に書きます。

`lib/util.rhai`

```rhai
const LIMIT = 5;                      // 外から util::LIMIT で読めます

fn shout(s) {
    s.to_upper() + "!"
}
```

`main.rhai`

```rhai
fn act() {
    import "lib/util" as util;
    notify(util::shout("hi"));        // HI!
}
```

- 名前は、フォルダー内の相対パスで、拡張子 `.rhai` は省略できます。使えるのは英数字・`_`・`-` と区切りの `/` だけです。`..`・絶対パス・ドライブ名・リンクで外を指すものは使えません。
- モジュールの中からも、この文書の関数(`notify` など)が使えます。権限もプラグイン本体と同じです。
- 同じモジュールは 1 回だけ実行され、結果は共有されます。モジュール同士が読み込み合う(循環)とエラーになります。1 つのプラグインで読み込めるのは読み込み中を含め 32 個まで、深さは最大 8 段です。関数の再帰と読み込みは同じ実行予算を消費するため、組み合わせによってはさらに浅い段数で停止します。モジュールのソースは合計 8 MiB まで、1 回の呼び出しの読み込み試行は 64 回までです。

---

## 7. 画面を作る

画面の機能は **権限なし** で、Rhai でも外部プロセスでも **同じ形** の JSON(Rhai ではマップ `#{ }` と配列 `[ ]`)を渡します。ここは要点だけです。くわしい形と上限は [docs/plugins-ui.md](docs/plugins-ui.md) にあります。

### 部品

`set_panel(widgets)`(拡張機能のカード)と `set_view(view, widgets)`(サイドバー・パネルの画面)に、部品の配列を渡します。各部品は `type` で種類を決めるマップです。画面を作り直すたびに全体を渡して構いません。

| type | 主な項目 | 説明 |
|---|---|---|
| `label` | `text` `tone` | 文章。`tone`: `normal` `dim` `info` `success` `warning` `error` |
| `heading` | `text` | 見出し |
| `separator` | | 区切り線 |
| `button` | `id` `text` `command` `arg` `primary` | ボタン |
| `input` | `id` `label` `value` `placeholder` `multiline` `command` `arg` | 入力欄。Enter(複数行は Ctrl+Enter)で確定 |
| `checkbox` | `id` `label` `checked` `command` `arg` | チェックボックス |
| `dropdown` | `id` `label` `options` `selected` `command` `arg` | 選択肢 |
| `slider` | `id` `label` `min` `max` `step` `value` `command` `arg` | つまみ(離したときに 1 回知らせる) |
| `list` | `id` `items` `command` `arg` | 一覧。`items` は文字列か `#{ id, label, detail, icon }` |
| `tree` | `id` `nodes` `command` `arg` | 木。`nodes` は `#{ id, label, detail, icon, expanded, children }` |
| `table` | `id` `columns` `rows` `command` `arg` | 表。`rows` は文字列(数値も可)の配列の配列。行を押すと **0 から数えた行番号** を知らせる |
| `progress` | `value` `label` | 進み具合(0.0〜1.0。`value` を省くと動き続ける) |
| `markdown` | `text` | Markdown(見出し・太字・コード・表・引用・一覧・リンク) |
| `row` | `children` | 横に並べる |
| `section` | `id` `title` `expanded` `children` | 折りたためるまとまり |
| `canvas` | `id` `width` `height` `shapes` `command` `arg` | 図形を描く面(`rect` `circle` `line` `polygon` `text`)。押した位置 `#{ x, y }` を知らせる |

- 入力欄・チェックボックス・ドロップダウン・スライダーは、値(`value` `checked` `selected`)を **書かない** と、作り直しても利用者の入力が残ります。書くとその値で上書きします。現在の値は `view_values("画面の id")` で読みます。
- 上限: 1 画面に部品 500 個、項目の合計 5,000 個、入れ子 8 段、定義 2 MB。超えると `set_view` がエラーになり、画面は直前のままです。

### 操作の受け取り

- 部品に **`command`**(自分のコマンドの短い `id`)を付けると、操作したときにそのコマンドが動きます。ボタンは `arg` がそのまま `command_arg()` に届き、そのほかの部品は `#{ view, widget, kind, value, arg }` が届きます。入力欄は、打っている途中では動かず、Enter で確定したときだけです。
- `command` がない部品の操作は、`on_ui(e)` に届きます。`e.kind` は `open`(画面が最初に表示された。ここで内容を作る)`click` `change`(入力のたび)`submit` `select`(一覧・木の項目の `id`、表の行番号、canvas の `#{ x, y }`)です。

```rhai
fn on_ui(e) {
    if e.kind == "open" {
        set_view("main", [
            #{ type: "input", id: "name", placeholder: "名前", command: "hello" },
            #{ type: "button", text: "あいさつ", primary: true, command: "hello" },
        ]);
    }
}

fn hello() {
    let name = view_values("main").name;
    notify(`こんにちは、${name}さん`);
}
```

### 画面・メニュー・設定・ステータス

```toml
[[contributes.views]]
id = "main"
title = "プロジェクト"
icon = "folder"        # 省略可。名前の一覧は docs/plugins-ui.md
location = "sidebar"   # "sidebar"(アクティビティバー)か "panel"(下部パネルのタブ)

[[contributes.menus]]
location = "editor/context"   # editor/context | explorer/context | editor/title(タブ右のボタン、最大 4 つ)
command = "hello"
extensions = ["md"]           # この拡張子のときだけ(省略ですべて)
selection = true              # 選択があるときだけ(エディター)
resource = "file"             # any | file | folder(エクスプローラー)
```

メニューから実行されたコマンドの `command_arg()` は `#{ path, isDir }` です。ステータスバーは `set_status(...)`、設定は `[[settings]]`(2 章)です。

### ダイアログ

```rhai
fn act() { quick_pick("開くファイル", ["a.txt", #{ label: "b.txt", description: "メモ", value: 2 }], "picked"); }
fn picked(r) { if r.ok && r.value != () { notify(`選択: ${r.value}`); } }   // 取り消しは r.value == ()
```

`quick_pick`(`multiple: true` で複数)・`input_box`(`password: true` で隠す)・`confirm`(ボタンの配列)があります。ダイアログには **出したプラグインの名前** が表示され、出ている間はキー入力が本文に届きません。短い間に何度も出すと「このプラグインを無効にする」が現れます。

### 本文の飾りと指摘

```rhai
set_decorations([
    #{ line: 3, col: 5, end_col: 12, kind: "highlight", color: "warning", hover: "ここを確認" },
    #{ line: 10, kind: "after", text: "  ← 後で直す", color: "dim" },
]);
set_diagnostics([#{ line: 3, col: 5, severity: "error", message: "ここが間違いです" }]);
```

- `kind`: `highlight`(背景)`underline` `line`(行全体)`gutter`(行番号の横の印)`after`(行末の文字)。`color` は `"#RRGGBB"` かテーマの色の名前(`error` `warning` `info` `success` `accent` `dim`)。
- 指摘の `severity` は `error` `warning` `info` `hint`。波線と「問題」パネルに出て、ステータスバーの件数にも数えられます(出どころにプラグイン名が出ます)。
- どちらも `path` を先頭に付けると(`set_decorations(path, items)`)、表示中でないファイルに付けられます。空の配列で消えます。

---

## 8. 外部プロセス型(Python・JavaScript ほか)

`runtime = "process"` にすると、プラグインは **別のプログラム** として動きます。標準入出力で JSON を 1 行ずつやり取りします(JSON-RPC 2.0)。Rhai 版と **同じ機能を、同じ権限の仕組みで** 使えます(9 章の対応表)。

```toml
id = "my-plugin"
name = "私のプラグイン"
runtime = "process"
command = ["python", "main.py"]
permissions = ["process"]           # 必須。ほかに必要なものも書く: ["process", "workspace.read"]
```

- 作業フォルダーはプラグインのフォルダーで、環境変数 `RUSTCODE_PLUGIN_ID` と `RUSTCODE_PLUGIN_DIR` が入ります(`PYTHONUTF8=1` も付くので、日本語版の Windows でも Python は UTF-8 で読み書きします)。
- **許可するまで起動しません。** 許可すると、そのプラグインは **あなたのアカウントでできることを何でもできます**(`workspace.read` などほかの権限の宣言は、プラグインが自分で守る約束にすぎず、RustCode は外部プログラムの動きを制限できません)。
- 無効化・再読み込み・許可の取り消し・アプリの終了では、`shutdown` を送って 0.5 秒待ち、まだ動いていれば **子や孫のプロセスまでまとめて終了** します。プラグインが終了したり落ちたりした理由は、拡張機能の画面と「出力」パネルに出ます(自動では再起動しません。「プラグイン: 再読み込み」で起動し直します)。

### SDK を使う(Python / JavaScript)

`sdk\python\rustcode.py` と `sdk\javascript\rustcode.js` は、通信を引き受ける 1 ファイルのライブラリです(標準ライブラリだけで動き、プラグインのフォルダーにコピーして使います。ひな形には入っています)。

呼び出し後にタブや選択範囲が変わるため、外部ひな形の例は元の文書を編集せず、結果を新しいタブに開きます。作成済みのひな形は自動更新されません。

Python:

```python
import rustcode

@rustcode.command("hello")                    # plugin.toml の [[commands]] の id
def hello(context, arg):
    if context.get("selectionTruncated", True):
        rustcode.window.notify("選択内容が省略されたため、新しいタブは作成しません")
        return
    name = context["selection"] or "世界"
    rustcode.editor.new_document(f"こんにちは、{name}!")

@rustcode.on("save")                          # イベント(startup open save change close activeEditor config workspace)
def on_save(context, data):
    print("保存:", context["name"])           # print() は「出力」パネルに出る

@rustcode.on_ui                               # command のない部品の操作
def on_ui(event, context):
    pass

rustcode.run()                                # 最後に呼ぶ
```

JavaScript(Node.js):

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

rustcode.run();
```

- 依頼(`rustcode.workspace.readFile(...)` など)は、Python では結果が出るまで待って値を返し、JavaScript では Promise を返します。失敗は `RustCodeError`(`.code` にエラー番号)です。例外が出てもプラグインは止まらず、トレースバックが「出力」パネルに出ます。
- 名前は、Python は `editor.replace_selection` のように snake_case、JavaScript は `editor.replaceSelection` のように camelCase です(JSON-RPC のメソッド名と同じ)。外部プログラムは Python が `rustcode.process`、JavaScript が **`rustcode.processes`** です(Node の `process` と重ならないように)。
- **結果が何度も届く依頼**(`process.spawn`、`timers.start`)にはコールバックを渡します: `rustcode.timers.start(callback, 300)`(1 回)、`rustcode.timers.start(callback, 1000, repeat=True)`(繰り返し)、`rustcode.process.spawn(["git", "log"], callback)`。コールバックには `{"task", "ok", "value", "error", "done", "context"}` が渡され、`rustcode.tasks.cancel(task)` で止められます。
- 一覧にない機能も `rustcode.call("メソッド名", 引数名=値)`(JavaScript は `rustcode.call("メソッド名", {引数})`)で呼べます。
- `context`(呼び出した時点のエディターの状態)は `{path, name, language, line, col, selection, selectionTruncated, workspace}` です。本文は含まれないので、必要なら `editor.get_text()` で読みます。**非同期の結果で編集するときは、`path` を渡してください**(別のファイルに切り替わっていたら失敗します)。

### 通信の決まり(ほかの言語で書く場合)

1. RustCode が起動直後に `initialize` を送ります: `{"id":"initialize","method":"initialize","params":{"protocol":1,"plugin":{...},"permissions":[...],"commands":[...]}}`。
2. プラグインは、受け取りたいイベントを答えます: `{"id":"initialize","result":{"events":["save","open"]}}`。
3. RustCode から `command`(`{id, function, arg, context}`)、`event`(`{name, data, context}`)、`ui`(`{event, context}`)が `id` つきで届くので、処理が終わったら同じ `id` で返事をします。通知の `task`(非同期の結果)と `shutdown`(終了してください)は返事が要りません。
4. プラグインからは、9 章のメソッド名で依頼を送ります(`id` を付ければ返事が返り、付けなければ通知です)。エラーは `{"error":{"code":-32001,"message":"…"}}`。コードは -32602(引数が不正)-32601(知らないメソッド)-32001(権限がない)-32002(失敗)-32003(読み書きの失敗)-32004(上限を超えた)-32005(今は使えない)です。
5. 標準出力は通信専用です(JSON でない行は「出力」パネルに記録されます)。デバッグの表示は標準エラー出力へ。

くわしい形・PowerShell の最小の例・制限は [docs/plugins-process.md](docs/plugins-process.md) にあります。

---

## 9. API の対応表(Rhai / JSON-RPC / SDK)

どの方式でも、同じ機能は同じ権限です。**JSON-RPC のメソッド名**(外部プロセス型が使う名前)に対応する Rhai の関数を並べます。Python の SDK は `rustcode.` + メソッド名の snake_case(`editor.get_text`)、JavaScript の SDK は `rustcode.` + メソッド名そのまま(`editor.getText`)です。引数の名前は camelCase です(`timeoutMs` `caseSensitive` `endCol`。Rhai のマップの項目は snake_case の `timeout_ms` `case_sensitive` `end_col`)。**非同期**は、Rhai ではコールバックで、Python では待って、JavaScript では Promise で結果を受け取ります。

<!-- api-table -->

| メソッド | Rhai | 権限 | 結果・備考 |
|---|---|---|---|
| `editor.get` | `editor_state()` `cursor_line()` `cursor_col()` `file_path()` `file_name()` `language()` | なし | `{path, name, language, line, col, selection, text, workspace}` |
| `editor.getText` | `get_text()` | なし | 文字列 |
| `editor.getSelection` | `selection()` | なし | 文字列 |
| `editor.setText` | `set_text(text, path)` | なし | `path` は省略可 |
| `editor.replaceSelection` | `replace_selection(text, path)` `insert(text)` | なし | `path` は省略可 |
| `editor.goto` | `goto(line, col)` | なし | |
| `editor.open` | `open_file(path)` | なし(フォルダー外は `fs`。開いたタブの本文を読むには `workspace.read`) | |
| `editor.newDocument` | `new_document(text, language)` | なし | `language` は省略可 |
| `editor.setDecorations` | `set_decorations(path, items)` | なし | 空の配列で消す |
| `editor.setDiagnostics` | `set_diagnostics(path, items)` | なし | 空の配列で消す |
| `languages.setCompletions` | `set_completions(language, items)` | なし | |
| `commands.run` | `run_command(id, arg)` | なし | 完全な ID は `plugin.<id>.<コマンド>` |
| `window.notify` | `notify(message)` | なし | |
| `log` | `log(message)` | なし | 「出力」パネルへ |
| `window.setStatus` | `set_status(id, text)` | なし | `id` `text` `tooltip` `command` |
| `window.setPanel` | `set_panel(widgets)` | なし | |
| `window.setView` | `set_view(view, widgets)` | なし | |
| `window.viewValues` | `view_values(view)` `panel_values()` | なし | `{部品の id: 値}` |
| `window.showView` | `show_view(view)` | なし | |
| `window.quickPick` | `quick_pick(items, callback)` | なし | **非同期** → 選んだ値か null |
| `window.inputBox` | `input_box(prompt, callback)` | なし | **非同期** → 文字列か null |
| `window.confirm` | `confirm(message, callback)` | なし | **非同期** → ボタンの文字列か null |
| `config.get` | `get_setting(key)` | なし | |
| `storage.get` | `storage_get(key)` | なし | 終了しても残る |
| `storage.set` | `storage_set(key, value)` `storage_remove(key)` | なし | null で削除 |
| `storage.keys` | `storage_keys()` | なし | |
| `timers.start` | `after(ms, callback)` `every(ms, callback)` | なし | ストリーム(`repeat` で繰り返し) |
| `tasks.cancel` | `cancel_task(task)` | なし | |
| `workspace.root` | `workspace_root()` | なし | |
| `workspace.list` | `workspace_list(path, recursive, callback)` | `workspace.read` | **非同期** |
| `workspace.findFiles` | `workspace_find(pattern, limit, callback)` | `workspace.read` | **非同期** |
| `workspace.search` | `workspace_search(query, options, callback)` | `workspace.read` | **非同期** |
| `workspace.readFile` | `workspace_read(path)` | `workspace.read` | 文字列 |
| `workspace.stat` | `workspace_stat(path)` | `workspace.read` | `{exists, isFile, isDir, size, modifiedMs}` |
| `workspace.writeFile` | `workspace_write(path, text)` | `workspace.write` | |
| `workspace.createDir` | `workspace_mkdir(path)` | `workspace.write` | |
| `workspace.rename` | `workspace_rename(from, to)` | `workspace.write` | |
| `workspace.delete` | `workspace_delete(path, permanent, callback)` | `workspace.write` | **非同期** |
| `fs.readFile` | `fs_read(path)` | `fs` | |
| `fs.writeFile` | `fs_write(path, text)` | `fs` | |
| `fs.list` | `fs_list(path, callback)` | `fs` | **非同期** |
| `fs.stat` | `fs_stat(path)` | `fs` | |
| `fs.createDir` | `fs_mkdir(path)` | `fs` | |
| `fs.rename` | `fs_rename(from, to)` | `fs` | |
| `fs.delete` | `fs_delete(path, permanent, callback)` | `fs` | **非同期** |
| `process.exec` | `process_exec(command, options, callback)` | `process` | **非同期** → `{code, stdout, stderr, truncated}` |
| `process.spawn` | `process_spawn(command, options, callback)` | `process` | ストリーム |
| `process.write` | `process_write(task, text)` `process_close(task)` | `process` | `close` で入力を閉じる |
| `http.request` | `http_request(options, callback)` `http_get(url, callback)` `http_post(url, body, callback)` | `network` | **非同期** → `{status, headers, body, truncated}` |
| `clipboard.readText` | `clipboard_text()` | `clipboard` | |
| `clipboard.writeText` | `set_clipboard(text)` | `clipboard` | |

<!-- /api-table -->

Rhai だけにあるもの: 文字列・JSON・正規表現・パスの補助関数(5 章)と `import`。外部プロセス型では、言語の標準ライブラリを使います(JSON も正規表現もあるため)。

---

## 10. 同梱のサンプル

`plugins` フォルダーに同梱しているのは、言語パック(14 章)だけです。そのまま動く例は `sdk\examples\`(Python と JavaScript)にあります。
Rhai のプラグインは、拡張機能の「新規作成」で作るひな形を手本にしてください。

## 11. デバッグと困ったとき

### どこを見るか

- **下部パネルの「出力」** に、`log(...)`・`print(...)`(Python は `print`、Node は `console.log`)・エラーのメッセージが `[プラグイン ID]` つきで出ます。まずここを見てください。
- エラーには **関数名と行・列** が付きます(例: `[todo-find] done(): Variable not found: x(12 行目 5 文字目)`)。コマンドの失敗は通知にも出ます。
- 書き換えて試すときは、コマンドパレットの「プラグイン: 再読み込み」です。再読み込みでは、動いている非同期の処理とプロセスはすべて止まり、`on_startup` が呼ばれます。
- 拡張機能の画面のカードには、読み込みの失敗、許可待ち、外部プロセスが止まった理由が出ます。「ソースを開く」で `main.*` が開きます。

### よくあるエラー

| 出たもの | 原因と直し方 |
|---|---|
| 「この操作には ○○ 権限が必要です」 | `plugin.toml` の `permissions` に足して、再読み込みして、確認画面で許可する |
| カードに「権限の承認を待っています」 | 確認画面で許可していない。「権限を確認」を押す |
| `Function not found: foo (…)` | 関数名の書き間違い、引数の数や型の違い(括弧の中の型が、渡した値の型です)。**呼び出す前に定義がなくてもかまいません** |
| `Variable not found: X` | 関数の外の `let` の変数は関数から見えません。`const` で定数式を書くか、`store_value` を使う(12 章) |
| コールバックの関数がない | `"done"` のように渡した名前の関数を書いていない |
| `プログラムが見つかりません: xxx` | `process_exec` などの `command[0]` が PATH にない。外部プロセス型は `command` の先頭 |
| 外部プロセス型が起動しない | カードに理由が出ます(`python` が PATH にない、など)。ターミナルで `python main.py` を試す |
| 動かない・時間切れ | 実行時間の上限(コマンド 2 秒、`on_change` 0.3 秒)。重い処理は `after` で分けるか、外部プロセス型にする |
| ダイアログが出ない | 別のダイアログ(権限の確認など)が先に出ている。それが片づいてから出ます |

### 外部プロセス型の通信を確かめる

ターミナルでプラグインのフォルダーに移り、`python main.py` を実行して、次の 1 行を貼り付けると、`initialize` の返事(受け取るイベント)が見られます。

```json
{"jsonrpc":"2.0","id":"initialize","method":"initialize","params":{"protocol":1,"plugin":{"id":"x","name":"x","dir":"."},"permissions":[],"commands":[]}}
```

### 動かしてみるテスト

同梱のサンプルは `editor\src\plugin\bundled_tests` のテストで、**インストール → 許可(テストの中だけ) → コマンド・画面の操作・ダイアログ → 結果** の順に動かして確かめています。自分のプラグインの確認にも同じ手順が使えます。許可は **テストの中でだけ** 行われ、同梱のものを自動で許可することはありません。

---

## 12. Rhai の書き方の注意

- **関数の外に書いた文は実行されません。** 関数の中で使えるのは、引数と関数内で定義した変数だけです。最初に行いたい処理は `on_startup()` に書きます。ただし、**関数の外の `const`** は、値が定数式(数・文字列・配列・マップ・それらの計算)なら、どの関数からも名前で読めます。`let` の変数は読めません。
  ```rhai
  const LIMIT = 5;                 // OK: どの関数からも読める
  const NAMES = ["a", "b"];
  fn act() { notify(`${LIMIT} 件 ${NAMES.len} 個`); }
  ```
- 呼び出しをまたいで値を残すには、`store_value` / `load_value`(終了すると消える)か、`storage_set` / `storage_get`(残る)を使います。
- **`s.trim()` は文字列そのものを書き換えて `()` を返します**(Rhai の仕様)。値として使うときは `strip(s)` です。同じく `s.replace(a, b)`・`s.pad(…)`・`s.truncate(n)`・`s.crop(…)` も文字列を書き換えて `()` を返します(`s.to_upper()` `s.to_lower()` `s.sub_string(…)` は新しい文字列を返します)。配列の `push` `pop` `sort` `reverse` `truncate` も、元の配列を書き換えます。
- **マップのキーは、書いた順ではなく名前順に並びます。** `json_parse` で読んで `json_stringify` で書くと、キーが並べ替わります。JSON の見た目をそのまま保って整えるときは `json_format(text)` を使います。
- 数の `/` は、整数どうしなら切り捨ての割り算です(`7 / 2` は `3`)。小数にするには `7.0 / 2` のようにします。
- 文字列の `len` と `sub_string(開始, 長さ)` は **文字数** で数えます(日本語も 1 文字)。
- 配列の `for (要素, 番号) in 配列 { … }` で番号も取れます。`try { … } catch (e) { … }` で失敗を受けられます(`e` は理由です)。
- `goto` は Rhai の予約語を利用した専用の書き方なので、`goto(行, 列)` の形でだけ使えます。
- Rhai の予約語(`go` `new` `match` `default` `spawn` `use` `with` `is` `case` `exit` `null` など)は、関数名や変数名に使えません。外部プログラムの起動が `process_spawn` という名前なのはこのためです。コマンドの関数名にも使えないので、`function = "new_file"` のように別の名前を指定します。
- `map` や `filter` に渡す `|x| ...` の中からは、**外側の変数が見えません**(`no_closure`)。外側の値が必要なときは `for` で書いてください。クロージャを変数に入れて持ち回ることもできません。結果を受け取る関数は、名前の文字列で渡します。
- `eval`・`curry`・`sleep` は使えません(待たずに `after` を使ってください)。`import` は 6 章のとおり、プラグインのフォルダーの中だけです。
- 本文を書き換える関数は、本文が **UTF-8 のテキスト** であることを前提にしています。スクリプトと `plugin.toml` も UTF-8 で保存してください。

---

## 13. 制限

暴走を防ぐため、次の上限があります。超えると中断され、「出力」パネルにエラーが出ます。

- 実行時間(Rhai): コマンド 2 秒、コールバック 0.5 秒、`on_startup` / `on_open` / `on_save` 0.5 秒、`on_change` 0.3 秒
- 命令数 2000 万回、関数呼び出しの深さ 48
- 文字列 32 MB、配列の要素 400 万個、マップの要素 10 万個
- 1 回の呼び出しで増えるメモリ 512 MB
- 1 回の呼び出しで依頼できる操作(通知・移動・ファイルを開くなど)200 個
- 同時に動かせる非同期の処理 64 個、回答待ちのダイアログ 16 個(1 つのプラグインは 4 個まで。1 つのプラグインが枠を使い切って、ほかのプラグインのダイアログを出せなくすることを防ぐため)
- 本文の飾り・指摘・入力候補は、1 つのプラグインが合計 32 MB まで(件数と文字数の上限だけでは、ファイルや言語を変えて繰り返すと数 GB になり、アプリごとメモリ不足で終了するため)。超えると「合計が大きすぎます」のエラーで、空の配列で消せば空きます
- ファイルの読み込み 16 MB、`new_document` 8 MB、通信の本文 16 MB、プロセスの出力 8 MB
- 画面に出す文字列は 1 つ 2,000 文字(markdown と入力欄の値は 20,000 文字、部品の `id` は 200 文字)で切り詰められます。ダイアログの題は 1 行 200 文字、選択肢の説明と補足は 500 文字、本文の飾りの `text` は 500 文字・`hover` は 2,000 文字、指摘の `message` は 2,000 文字です(長い文字列を毎フレーム描くと、画面が止まるため)
- `storage_set` は、大きな値(1 回で数百 KB 以上)を続けて保存できません(保存のたびにファイル全体を書くので、毎秒 8 MB 相当の速さまで。超えると「保存の間隔が短すぎます」のエラー)
- `on_change` が 0.15 秒より長くかかる状態が 3 回続くと、失敗が続いたときと同じように呼ぶのをやめます(再読み込みで再開)。`every` / `after` / `process_*` などの結果を受け取る関数が 3 回続けて失敗するか、0.25 秒より長くかかると、そのプラグインの非同期の処理をすべて止めます
- `log` / `print` の複数行の文章は、1 行ずつ `[プラグインの ID]` を付けて「出力」パネルに残します(別のプラグインや本体の行に見せかけられません)
- `fs_*` と `open_file` は、開いているフォルダーとは別のネットワークドライブのパスを断ります(つながらないドライブを調べると、RustCode が止まるため)
- インストールできるのは、Rhai のプラグインでファイル 500 個・合計 20 MB まで、外部プロセス型で 3,000 個・50 MB までです。シンボリックリンク・`.git`・`__pycache__` はコピーされません。
- 権限のないプラグインはサンドボックスの中で動きますが、利用者が開いている文章の内容は読み書きできます。プラグインが `open_file` で開いたファイルは、`workspace.read`(か `fs`)がなければ本文を読めません(空に見えます)。RustCode の設定フォルダーの中のファイルは、権限があっても開かせません。外へ送るには `network` などの権限が要ります。信頼できるプラグインだけを使ってください。
- **保存領域(`storage_*`)と設定(`get_setting`)は、プラグインの ID とフォルダー名に結び付いています。** フォルダー名の大文字・小文字は区別しません。読み込み時にフォルダーの削除や別のフォルダーによる同じ ID の使用を検出すると、以前の設定を外し、保存ファイル `data\plugin-storage\ID.json` を毎回別の `data\plugin-storage\.retired-…\ID.json` に退避します。以前の退避ファイルは上書きしません。別の RustCode が同じ保存領域を使用中の場合や退避に失敗した場合は、新しい持ち主への切り替えを中止します。持ち主の記録がない旧版のデータは、最初にその ID を登録したフォルダーが引き継ぎます。API キーなどを保存していた場合は、退避したファイルにも値が残ることに注意してください。
- プラグインが画面に出せるものは、見間違いに注意してください。ダイアログにはプラグインの名前(と、名前が ID と違うときは、変えられない ID)が出ますが、通知(右下)・ステータスバーの文字(ホバーの説明にプラグイン名が出ます)・パネルの絵(`canvas` は自分の領域の中を自由に描けます)は、本体の表示と似せて作れます。本体の「権限を確認する画面」は、利用者の操作でしか開かず、プラグインの画面とは別の大きなダイアログで、プラグインは許可も取り消しもできません。コマンドパレットのプラグインのコマンドには先頭に、サイドバーの画面の見出しには末尾に、プラグインの ID が付きます(コマンドの題が `ID: ` で始まるものはそのまま)。

---

## 14. Language packs / 言語パック

**日本語の要約:** RustCode の画面は英語が既定です。ほかの言語は「言語パック」プラグインで足せます。
`plugin.toml` に `[[contributes.translations]]`(`language`、`name`、`file`)を書き、`{"英語の原文": "訳文"}` の
JSON を置くだけです。コードも権限も要らず、承認の確認も出ません。選んだ言語は設定の `display_language`
(既定 `"auto"` = 言語パックが入っていればそれを使い、なければ英語。英語に固定するなら `"en"`)に保存され、設定画面の「Display Language」かコマンド「Preferences: Configure Display Language」で
すぐに切り替わります。同梱の `plugins/japanese-language-pack` が見本です。

### For plugin authors

The UI language setting defaults to **Automatic**: if a language pack is installed it is used (the one matching the OS language; a single installed pack is used as is; several packs with no match fall back to English); with no pack installed the UI is English. Choose `English` to pin English even when a pack is installed.
A language pack is a plugin that contains one or more JSON translation tables and nothing else.
Bundled packs (all audited by the tests): `japanese-language-pack` (ja), `chinese-simplified-language-pack` (zh-CN), `chinese-traditional-language-pack` (zh-TW), `korean-language-pack` (ko), `french-language-pack` (fr), `german-language-pack` (de), `spanish-language-pack` (es), `portuguese-brazil-language-pack` (pt-BR) and `russian-language-pack` (ru). The Extensions view labels them "Language Pack" and shows no permission section. Folder order decides the order of the language list.

```toml
id = "my-language-pack"
name = "My Language Pack"

[[contributes.translations]]
language = "ja"            # language id: 1-16 of A-Z a-z 0-9 - _ ("en" is built in and reserved)
name = "日本語"             # the language's own name, shown in the language picker
file = "i18n/ja.json"      # relative path inside the plugin folder, must end in .json
```

- A plugin may contribute up to 8 languages; a language id may appear once per plugin. Several plugins
  may contribute the same language: their tables are merged (the plugin that loads first wins on conflicts).
- **A translations-only plugin executes no code**: no `main` script, no `[[commands]]`, no `permissions`.
  It therefore loads without any permission and without a consent dialog. (If the same plugin also has
  code or permissions, the usual approval applies and its packs are loaded only once it is approved.)
- Packs are loaded only from plugins that are installed, **enabled** and loaded without errors. They are reloaded
  whenever plugins are reloaded or enabled/disabled, so a change applies immediately (no restart).
- If the selected language's pack disappears (plugin disabled or removed), the UI falls back to English.
  The `language` setting is **not** changed, so the language returns when the pack comes back.

#### Translation file format

A flat JSON object `{"English source text": "translation"}`. The keys are the exact English strings used in the
code (see `docs/i18n-keys.json` for the full list).

```json
{
  "//": "keys starting with // are comments and are ignored",
  "Open Folder…": "フォルダーを開く…",
  "Saved {name}": "{name} を保存しました"
}
```

- Placeholders are written `{name}` (letters, digits, `_`). A translation **must use exactly the same placeholder
  names** as its key; it may reorder them. An entry whose placeholders differ is ignored (English is shown) and a
  warning is written to the Output log once, at load time. `{{` and `}}` stand for literal braces.
- Limits: file at most 2 MiB, 20 000 entries, key at most 2 000 bytes, value at most 8 000 bytes. Non-string values,
  empty translations and `//` keys are ignored. A broken file is skipped (logged); it never crashes the editor.
- Missing keys simply show English.
- Safety rules applied to every pack: control characters, invisible characters and bidirectional-text controls are
  removed from translations; a translation may not be much longer than its English text or contain more line
  breaks; at most 20 warnings are logged per file. The strings of the permission prompt, the "trust this
  folder / repository" prompts and the permission labels of the extension cards (`i18n::LOCKED_KEYS`) **cannot be
  translated**: entries for them are ignored and they are always shown in English, so that a language pack can never
  change what "Allow" means or make a risky permission look harmless. Do not include them in your pack
  (`i18n::audit` lists them under "extra").

#### Checking a pack

`i18n::audit(pack_json, keys)` (in `src/i18n.rs`) returns the keys the pack **lacks**, the keys it has that no code
uses (**extra**) and the **placeholder mismatches**. Regenerate the list of all keys from the source with:

```
unset NO_COLOR
RUSTCODE_DUMP_I18N=1 bash check.sh test dump_i18n_keys     # writes docs/i18n-keys.json
bash check.sh test every_bundled_pack                  # audits every plugins/*-language-pack: missing, extra, placeholder mismatches and layout (overlap, off-screen text) all fail
```

### For RustCode developers (Rust API)

```rust
use crate::i18n::{t, tf};   // `tr!` is exported at the crate root: `use crate::tr;`

ui.label(t("Open Folder…"));                                   // -> Cow<'static, str>
ui.label(tf("Saved {name}", &[("name", &file)]));              // -> String
ui.label(tr!("Saved {name}", name = file));                    // same as tf
const TITLE: &str = crate::i18n::mark("Display Language");     // no-op marker for const tables; show with t_dyn(TITLE)
```

- Keys are **string literals** (a scanner extracts `t("…")`, `tf("…"`, `tr!("…"` and `mark("…")`).
- Never build a sentence by concatenation; use one key with `{placeholders}`. For plurals use two keys or neutral wording.
- Strings are looked up every frame (English: no lock, no allocation), so there is no cache to invalidate.
- The language is `Settings::language` (default `"auto"`); `i18n::set_language`, `available_languages`,
  `set_packs` and `parse_pack` manage the state.
