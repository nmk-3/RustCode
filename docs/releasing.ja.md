# RustCode のリリース手順

[English](https://github.com/nmk-3/RustCode/blob/main/docs/releasing.md)

Windows 上で、安定版 Rust（x86_64 MSVC）、Visual Studio C++ ビルドツール、Windows SDK を用意し、リポジトリのルートで以下のコマンドを実行してください。統合テストには Git、Python 3、Node.js も必要です。

## ビルドと検証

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

パッケージングスクリプトは `editor/Cargo.toml` のバージョンと、`CHANGELOG.md` の対応するセクションを読み取ります。`editor/Cargo.lock` も同期させてください。例として `0.3.3` と `## v0.3.3` のように、安定版の3要素のバージョン番号を使用します。

- 既定のビルドでは、バージョンを固定した [Inno Setup 7 コンパイラー](https://github.com/jrsoftware/issrc/releases/tag/is-7_1_1) をダウンロードし、実行前に SHA-256 を照合してポータブルモードで展開します。ステージングフォルダーとともにコンパイラーを削除します。
- `CARGO_TARGET_DIR` が設定されていない場合、パッケージングでは `target-dist-release` を使用します。出力先は `dist` です。再ビルド前に、起動中の `dist\rustcode.exe` を終了してください。
- 既存のコンパイラーを使うには `.\packaging\windows\package.ps1 -CompilerPath 'C:\Program Files\Inno Setup 7\ISCC.exe'` を実行します。ポータブル版のみをビルドする場合は `.\packaging\windows\package.ps1 -PortableOnly` を使用します。
- インストールテストは、既存の RustCode やショートカットがないクリーンな Windows アカウントで実行してください。テストは一時的な使い捨てディレクトリにアプリを登録し、スタートメニューのショートカットを確認します。共通ファイルおよび選択した言語のファイルを ZIP 版とハッシュで照合し、新規英語インストール時の空のローカルプラグインフォルダー、代表的な言語選択（全10言語を検証するには `-AllLanguages` を指定）、未選択の旧言語パックの保持、変更したファイルへの再インストール、アンインストールを検証します。再インストールとアンインストールで設定と自作プラグインが保持されることも確認します。`-Launch` を指定すると、両ビルドを起動して終了するテストも実施します。ヘッドレスランナーではこのオプションを省略してください。
- 更新テストでは `-UpgradeFrom` に続けて、信頼できる旧 RustCode Setup EXE のパスを指定します。テストは旧版を先にインストールし、Setup が同じディレクトリを選択すること、設定と自作プラグインを保持すること、検証済みの更新の場合に限り旧版と更新先のバージョンを記録することを確認します。公開前に信頼できる以前のリリースで実施してください。新規インストールには更新記録がなく、同一バージョンの再インストールでも更新記録が作成されてはいけません。更新後のアプリが変更履歴を一度だけ表示し、未変更の新規インストールでは表示しないことを確認してください。`/LANG` を指定しない場合、インストーラーは以前の Setup の選択言語を使用します（旧 v0.3.0 からの更新も含む）。新しいアップデーターは現在有効な対応言語を指定する必要があります。明示的な `/LANG` は以前の言語選択に優先します。単一の Setup 配布ファイルには全言語が含まれますが、展開するのは選択された言語パックだけです。既存の未選択言語パックは削除しません。

## コンパクトな更新要約

`CHANGELOG.md` の各新バージョンのセクションには、詳細の前に2言語の短い要約を記載します。見出しは正確に `### Update summary (en)` と `### Update summary (ja)` とし、それぞれ以下の形式で、各言語に翻訳した項目名と説明を1行ずつ、必ず4項目記載してください。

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

- 見出しは固定の ASCII マーカーです。各ブロックは次の `###` 見出しまたはバージョンセクションの末尾で終了します。4つの項目名はリリースに応じて変更できますが、英語と日本語で同じ変更内容を説明してください。
- 各項目名は UTF-8 で1～80バイト、説明は1～320バイトとし、本文中に改行、リンク、HTML、Markdown の装飾を含めないでください。項目名を囲む `**` だけがマークアップです。小さなウィンドウにも収まる短い文を使い、長いインストール手順を要約行にコピーしないでください。
- 要約の下に従来の詳細な変更内容、制約、インストール・更新手順、リンクを残してください。全プラットフォームで、対応するバージョンセクション全体を引き続き `RELEASE_NOTES.md`（最大64 KiB）に収録します。コンパクトなダイアログは既存の形式を変更せずに要約行を読み取ります。英語・日本語の両方の要約をプレビューし、**View full changelog** が引き続き全詳細を開くことを確認してください。新形式のない既存の変更履歴も読めます。要約を追加するためだけに公開済みリリースや過去のセクションを書き換えないでください。

今後のリリースでは、各バージョンの変更履歴に上記の英語・日本語の要約を4項目ずつ追加してください。見出しは固定、項目名は80バイト以内、説明は320バイト以内の短い一行とし、詳細な変更内容やインストール方法・注意点は従来どおり残します。

### 公式言語パックの互換性

翻訳カタログまたは同梱パックの内容が変更された場合は、改行を LF に正規化した同梱マニフェストと翻訳ファイルの SHA-256 フィンガープリントを `editor/src/plugin/official_fingerprints.rs` で再生成し、厳格な i18n テストと公式パックの識別テストを実行します。次の本体バージョンを公開する前に、別の配布リポジトリ [RustCode-Plugins](https://github.com/nmk-3/RustCode-Plugins) に、その**正確な本体バージョン**に対応するカタログと配布ファイルを準備してください。公開済みリリースと過去の配布記録を保持し、旧配布ファイルやタグを新版の本体と互換であるかのように再利用しないでください。

Setup は既存の未選択言語パックを意図的に保持します。旧パックの内容が新しい本体の公式フィンガープリントと一致しなくなった場合、該当パックを対応するインストーラーまたは適切な信頼できるパッケージから手動で更新するまでは、公式更新を安全に拒否することがあります。公式パックの識別を成功させるために無関係のユーザープラグインを削除したり上書きしたりしないでください。公式配布の信頼モデルは [公式プラグイン](official-plugins.md) を参照してください。

## GitHub からの公開

1. 変更をコミットし、`main` を Push します。[CI](https://github.com/nmk-3/RustCode/actions/workflows/ci.yml) の **check**、**check-linux**、**package**、**package-linux** ジョブ、および [macOS (Apple Silicon)](../.github/workflows/macos-preview.yml) のネイティブジョブの成功を待ちます。Windows、Linux、Apple Silicon のジョブはプラットフォームごとに別の配布物を作成します。
2. GitHub Desktop の **History** を開き、検証済みコミットを右クリックして **Create Tag** を選択し、新バージョンと一致するタグを入力します。タグを origin に Push します。
3. [Release](https://github.com/nmk-3/RustCode/actions/workflows/release.yml) はタグに対して Windows/Linux の CI を再実行し、Apple Silicon Mac のネイティブジョブも実行します。すべて成功すると検証済みの成果物から**下書き**を作成します。バージョン不一致またはジョブ失敗時はリリースを停止します。
4. [Releases](https://github.com/nmk-3/RustCode/releases) を開き、下書きを確認します。Windows Setup とポータブル ZIP、Linux tarball、Apple Silicon の macOS ZIP、およびそれぞれの `.sha256` の**計8点**がアップロードされていることを確認してください。GitHub が生成するソースアーカイブは数に含めません。ダウンロードしたファイルを対応するハッシュファイルと照合します。クリーンな Windows アカウント、Ubuntu 24.04 デスクトップ、Apple Silicon Mac またはネイティブ ARM64 VM でテストし、実際に確認できた範囲を報告してください。Intel の公式プレビュー配布は v0.3.3 が最後です。以降は Intel 向け配布物を追加せず、過去の配布物は削除しないでください。正式リリースでは GitHub の prerelease チェックボックスをオフにします（v0.3.2 から Apple Silicon は正式版、v0.3.3 の次のリリースから Linux x86_64 も正式版です）。確認後、**Publish release** を選択します。

Windows バイナリは未署名です。macOS バンドルはアドホック署名のみで、Developer ID 署名・公証はありません。ダウンロードしたアプリの起動が Gatekeeper で阻止される場合があります。ハッシュは**同一ビルド**のファイルと照合してください。今後署名を導入する場合は、ハッシュ計算とパッケージテストの前に署名します。Inno Setup の `AppId` は更新間で変更しないでください。

## 公開前の確認

`main` の Windows・Linux CI と macOS Apple Silicon のジョブが成功したコミットに、`editor/Cargo.toml` と一致するタグを付けて送信します。タグの Release ワークフローは再検証して下書きを作ります。Windows のインストーラー・ZIP、Linux の `tar.xz`、Apple Silicon Mac の ZIP と各 `.sha256`（配布物4種・計8点）をダウンロードして照合し、対象 OS で試してから公開します。v0.3.2 から Apple Silicon は正式版、v0.3.3 の次のリリースから Linux x86_64 も正式版です。Intel プレビュー版は v0.3.3 が最後となり、以降の Intel CI・公式配布物・公式更新はありません。過去のリリースは残します。

## Linux 開発ビルド

Linux x86_64 は v0.3.3 の次のリリースから正式版です。検証済みの基準は Ubuntu Desktop 24.04 とし、未検証の環境は区別して報告してください。インストーラーではなく、ポータブルな tar.xz を配布します。Ubuntu のネイティブ依存は [CI の Linux ジョブ](../.github/workflows/ci.yml) とそろえてください。Rust の安定版、Git、Node.js、Python 3 を使用します。

```sh
rustup component add clippy rust-analyzer rust-src
cargo clippy --manifest-path editor/Cargo.toml --locked --all-targets -- -D warnings
RUSTCODE_I18N_STRICT=1 cargo test --manifest-path editor/Cargo.toml --locked
cargo run --manifest-path editor/Cargo.toml --locked
```

- 設定には `$XDG_CONFIG_HOME/rustcode`（既定は `~/.config/rustcode`）を使います。実行時データとユーザープラグインは、それぞれ `$XDG_DATA_HOME/rustcode/data` と `$XDG_DATA_HOME/rustcode/plugins`（既定のデータルートは `~/.local/share`）に分かれます。`RUSTCODE_HOME` によるポータブル構成を優先します。
- ヘッドレス CI ではビルド、回帰テスト、SDK を検証します。X11 と Wayland のタイトルバー・ターミナル・ファイルダイアログ・クリップボードは各デスクトップで別に確認します。ファイルマネージャーで表示する機能には `xdg-utils` の `xdg-open` が必要です。Wayland のプラグイン向けクリップボードはコンポジターが対応するプロトコルに依存します。
- 配布アーカイブをビルドするには、Ubuntu 24.04 x86_64 で `bash packaging/linux/package.sh` を実行します。既定の出力は `dist/` です。タグでビルドする場合は `RUSTCODE_RELEASE_TAG=v0.3.3` のように指定します。
- 公開前に `sha256sum -c RustCode-v*-linux-x86_64.tar.xz.sha256` で確認し、展開後に `./rustcode` を実行します。CI は X11 のウィンドウ表示を確認します。Ubuntu の実デスクトップまたは VirtualBox 上で起動、編集、保存、ターミナル、ファイルダイアログとクリップボードを確認してください。Wayland は別セッションで確認します。

## macOS パッケージ

Release ワークフローは **macOS (Apple Silicon)** のネイティブジョブを実行します。`RustCode-v…-macos-arm64-preview.zip` を対応するハッシュファイルで確認してください。Apple Silicon の ZIP を Windows、Linux の配布物とともに保持し、新規 Intel ZIP を公開しないでください。従来の自動アップデーターとの互換性のため、歴史的な `-preview.zip` というファイル名を維持します。[macOS のビルドと Finder のスモークテスト手順](../packaging/macos/README.md) を参照してください。Apple Silicon ビルドは macOS 14.0 を対象としますが、全 OS・ハードウェアの組み合わせで動作確認済みであることを示すものではありません。v0.3.3 以前の Intel 向け公開資産・タグは変更しません。旧 Intel 版の更新機能は自分のアーキテクチャと完全一致する配布物のみ確認するため、Intel 向け配布物がなくなると検証エラーを表示する場合があります。ARM 版を取得することはありません。

## アーカイブ更新のメタデータと検証

- **アーカイブマーカーと変更履歴：** Windows ZIP と Linux `tar.xz` はパッケージの最上位ディレクトリ、Apple Silicon Mac の ZIP は `RustCode.app/Contents/Resources/` に `rustcode-archive.json` と `RELEASE_NOTES.md` があることを確認します。マーカーはパッケージされた Cargo バージョンと対応する種類（`windows-x64-zip`、`linux-x86_64`、`macos-arm64`）を含む必要があります。過去の `macos-x86_64` マーカーの認識は残しますが、公式 macOS パッケージ作成では新規生成しません。`RELEASE_NOTES.md` はそのリリースに対応する `CHANGELOG.md` のセクションのみ（UTF-8 で最大64 KiB）を含みます。
- **ハッシュマニフェスト：** Windows ZIP には同梱プラグインファイルの SHA-256 をソート順で記載した `rustcode-plugins.sha256` を含めます。Windows ZIP と Linux `tar.xz` の両方には、マーカーとハッシュ一覧自体を除く全管理対象ファイル（`RELEASE_NOTES.md` を含む）の SHA-256 をソート順で記載した `rustcode-payload.sha256` を含めます。Mac バンドルは追加のハッシュ一覧ではなくアドホック署名を使用します。Windows Setup は同じ `RELEASE_NOTES.md` をインストールしますが、アーカイブマーカーやハッシュマニフェストは含めません。
- **公開前のスモークテスト：** 新たな単独の配布ファイルは不要です。公開前に全ハッシュとファイルパスを確認したうえで、更新確認と延期、対応アーキテクチャで同じインストール先への正常更新、再起動時の変更履歴の一度だけの表示、2回目の更新（管理対象の復旧バックアップが最大1つであること）、設定と自作プラグインの保持、認識できないファイルやバックアップのために更新できない場合の安全な拒否、失敗・ロールバック時の挙動をスモークテストします。静的な確認やパッケージビルドの成功だけでは、ネイティブ環境でのアップデーターの動作が確認されたことにはなりません。

### Windows ZIP の更新復旧

Windows では RustCode が終了した後に別のヘルパーが必要です。対応するネイティブ Windows 環境に使い捨てのインストール先を用意し、公開前に旧版バックアップの入れ替えも含めて、同じ場所への1回目・2回目の更新をテストしてください。管理されたテストで、旧パッケージが移動された後、元のパスが復元される前に、復旧ジャーナルを残したまま意図的に更新を停止します。対象のインストール先に隣接する所有者専用の `.rustcode-updates-<32 lowercase hex>` キャッシュに保持された、そのキャッシュ自身のヘルパーを実行します。

```powershell
& '<affected cache path>\rustcode-archive-helper.exe' --internal-rustcode-archive-recover-v1
```

実際のキャッシュのフルパスに置き換えてください。そのキャッシュ自身のヘルパーだけを使い、追加の引数は指定しません。このモードは復旧専用です。元のインストール先が存在しないときに検証済みの旧パッケージを復元するものであり、新版を適用したり何かをダウンロードしたりするものではありません。終了ステータス（成功は `0`、拒否は `1`）を確認し、復元された元の実行ファイルを開いてください。ユーザーデータと自作プラグインが保持されることを確認し、ジャーナルやバックアップが変更されている場合、RustCode が起動中の場合、元のインストール先が存在する場合に拒否することもテストします。信頼が失われたヘルパーではなく、既知のオリジナルのヘルパーバイナリで試験してください。Windows で明示的な復旧手順を確認し、プラットフォーム非依存のマニフェストチェックだけで済ませないでください。

ユーザーに専用の復旧キャッシュを削除したり検証を回避したりするよう案内してはいけません。復旧が拒否された場合は、キャッシュ全体（`previous`、`replacement`、`retiring`、`swap.json`、保留中のチケット、存在する場合は元のヘルパーを含む）と残存するインストールファイルを、サポートに備えて保持してください。元のインストール先がまだ存在する場合、明示的な復旧モードは適切ではありません。代わりに通常起動時に、中断された更新の検証済みの復旧が試行されることがあります。これらはリリース時の検証要件であり、クラッシュや停電に対する完全な安全性を主張するものではありません。
