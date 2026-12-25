# RustCode for Linux (preview)

Portable x86-64 preview build for Ubuntu Desktop 24.04, Debian 13, or other Linux desktops with glibc 2.39 or later. Rust and administrator privileges are not required.

## Install and launch

The archive is unsigned. Verify it against the accompanying SHA-256 checksum before extracting:

```sh
sha256sum -c RustCode-v*-linux-x86_64.tar.xz.sha256
```

Extract the entire archive into a directory you own and run `./rustcode` from the extracted folder (optionally pass a file or project directory as an argument). Keep the bundled `plugins` directory alongside the executable.

## Storage and updates

- **Data locations:** Preferences are stored in `~/.config/rustcode` (`$XDG_CONFIG_HOME`), runtime data in `~/.local/share/rustcode/data`, and user plugins in `~/.local/share/rustcode/plugins` (`$XDG_DATA_HOME`). Setting `RUSTCODE_HOME` switches to a portable root.
- **Confirmed archive updates:** On supported archives in a directory you own, each update asks for confirmation. The updater verifies the archive, keeps the current installation path, and retains at most one managed previous package for recovery. If the existing recovery backup cannot be verified, the updater refuses to replace the current package. Save your work and quit RustCode to apply an approved update, then start RustCode from the usual location again to see that version's release notes once.
- **Manual updates:** For older archives such as v0.3.0, or if the directory cannot be updated safely, verify the new `.tar.xz` and extract it manually in a directory you own. Do not run RustCode with `sudo` to update it.

## Requirements and notes

- A graphical X11 or Wayland session and working graphics libraries are required.
- **X11:** Install `libxkbcommon-x11-0`.
- **File dialogs:** Opening a file/folder or using Save As requires a working `xdg-desktop-portal` file chooser backend or `zenity`.
- **Fonts:** Install a CJK font (for example `fonts-noto-cjk`) for Japanese, Chinese, or Korean text.
- **VM graphics fallback:** If a VM hits graphics errors, try:
  ```sh
  LIBGL_ALWAYS_SOFTWARE=1 WGPU_BACKEND=opengl ./rustcode
  ```
- **Integrations:** Opening the file manager requires `xdg-utils` (`xdg-open`). Git integration requires `git`. External plugins require their own interpreter.
- **Run (F5):** Uses the declared interpreter for executable `.sh` scripts and `/bin/sh` for non-executable `.sh` files. Each Run starts a fresh shell rather than typing into a live terminal session.

## 日本語

Ubuntu Desktop 24.04・Debian 13 などの x86_64 向けプレビュー版（glibc 2.39 以上）です。Rust の導入や管理者権限は不要です。

- **導入と起動:** 配布アーカイブは未署名のため、展開前に `sha256sum -c RustCode-v*-linux-x86_64.tar.xz.sha256` で照合してください。自分が所有するフォルダーへ丸ごと展開し、`./rustcode` を実行します（同梱の `plugins` フォルダーは実行ファイルと同じ場所に残してください）。
- **自動更新:** 対応アーカイブ版では更新ごとに確認し、検証後に現在と同じ場所へ新版を適用します（復旧用の管理バックアップは最大 1 世代。既存バックアップを検証できない場合は置き換えを中止します）。作業を保存して終了し、普段と同じ場所から起動すると更新後の初回のみ変更履歴が表示されます。旧版（v0.3.0 など）や安全に更新できない配置では、新しい配布物を検証して手動展開してください（`sudo` で更新しないでください）。
- **必要な環境:** X11 では `libxkbcommon-x11-0`、ファイル選択・別名保存には動作する `xdg-desktop-portal` のファイル選択バックエンドまたは `zenity` が必要です。日本語表示には `fonts-noto-cjk` などの日本語フォントを推奨します。VM で描画エラーが出る場合は `LIBGL_ALWAYS_SOFTWARE=1 WGPU_BACKEND=opengl ./rustcode` を試してください。
