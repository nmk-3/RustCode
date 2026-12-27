# Japanese Language Pack / 日本語 言語パック

## English

RustCode selects the display language automatically by default. Permission prompts remain in English. This plugin adds a Japanese translation of the UI (menus, commands, settings, dialogs, messages). It runs no code and needs no permissions.

### Install

1. Put this folder (`japanese-language-pack`) in RustCode's `plugins` folder, or use `Plugins: Install from Folder…` in the Command Palette and pick this folder. It is also included in the distribution's `plugins` folder.
2. Run `Plugins: Reload` (or restart RustCode).

### Select the language

- Command Palette (`Ctrl+Shift+P`) → `Preferences: Configure Display Language` → `日本語`.
- Or open Settings → `Display Language`.
- Choose `English` to go back. The choice is saved as `"display_language": "en"` in `settings.json`.

### Make your own language pack

1. Create a plugin folder with a `plugin.toml` that has no `main` script and contains:

   ```toml
   [[contributes.translations]]
   language = "fr"          # language id (letters, digits, - and _)
   name = "Français"        # the name shown in the language picker
   file = "i18n/fr.json"
   ```

2. `i18n/fr.json` is a flat JSON object: `{ "English text": "Translation" }`. The keys are the English strings of the UI. A full list of keys is in `docs/i18n-keys.json` of RustCode (regenerate it with `RUSTCODE_DUMP_I18N=1 bash scripts/check.sh test dump_i18n_keys`).
3. Keep placeholders such as `{name}` or `{count}` exactly as in the key (you may reorder them). An entry whose placeholders differ is ignored and English is shown.
4. Keys starting with `//` are comments. Missing keys fall back to English. The permission prompt and the "trust this folder" prompts always stay in English (`i18n::LOCKED_KEYS`); do not translate them, the entries are ignored.
5. Check your pack against the code: `bash scripts/check.sh test every_bundled_pack_matches_the_source_keys` shows how `i18n::audit` reports missing, extra and mismatched entries.
6. The messages `cannot`, `could not`, `failed`, `error`, `not found`, `unknown`, `invalid`, `no such`, `there is no`, `truncated`, `stopped`, `aborted`, `warning`, `please` and `first` are used to pick the icon (error / warning) of notifications; translate them to the words your translated messages use.

## 日本語

RustCode の既定の表示言語は「自動」です。このプラグインでメニュー・コマンド・設定などを日本語にできます。権限の確認は英語のままです。コードは実行せず、権限も要りません。

### インストール

1. このフォルダー(`japanese-language-pack`)を RustCode の `plugins` フォルダーに置きます。または、コマンド パレットの「プラグイン: フォルダーからインストール…」(`Plugins: Install from Folder…`)でこのフォルダーを選びます。配布物の `plugins` フォルダーには最初から入っています。
2. 「プラグイン: 再読み込み」(`Plugins: Reload`)を実行するか、RustCode を再起動します。

### 言語を選ぶ

- コマンド パレット (`Ctrl+Shift+P`) →「基本設定: 表示言語の設定」(`Preferences: Configure Display Language`) →「日本語」。
- または、設定の「表示言語」(`Display Language`)から選びます。
- 英語に戻すには `English` を選びます。選択は `settings.json` の `"display_language": "en"` に保存されます。

### 自分の言語パックを作る

1. `main` スクリプトのない `plugin.toml` を持つプラグイン フォルダーを作り、次を書きます。

   ```toml
   [[contributes.translations]]
   language = "fr"          # 言語 ID(英数字と - と _)
   name = "Français"        # 言語の選択に出る名前
   file = "i18n/fr.json"
   ```

2. `i18n/fr.json` は平らな JSON です: `{ "英語の原文": "訳文" }`。キーは画面の英語の文字列そのものです。全キーの一覧は RustCode の `docs/i18n-keys.json` にあります(`RUSTCODE_DUMP_I18N=1 bash scripts/check.sh test dump_i18n_keys` で作り直せます)。
3. `{name}` や `{count}` などの穴は、キーと同じ名前で残してください(順番は入れ替えられます)。穴が合わない項目は無視され、英語で表示されます。
4. `//` で始まるキーはコメントです。訳がないキーは英語で表示されます。権限の確認と「フォルダーを信頼するか」の確認は、安全のため常に英語です(`i18n::LOCKED_KEYS`)。訳しても無視されます。
5. `bash scripts/check.sh test every_bundled_pack_matches_the_source_keys` が `i18n::audit` を使って、不足・余り・穴の食い違いを調べます。
6. `cannot`、`could not`、`failed`、`error`、`not found`、`unknown`、`invalid`、`no such`、`there is no`、`truncated`、`stopped`、`aborted`、`warning`、`please`、`first` は、通知のアイコン(エラー/警告)の判定に使います。訳文の通知で使う言い回しに訳してください。
