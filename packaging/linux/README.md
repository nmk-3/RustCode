# RustCode for Linux (preview)

Portable x86-64 build. Use Ubuntu Desktop 24.04, Debian 13, or another
desktop with glibc 2.39 or later. Rust and administrator privileges are not
needed. The archive is unsigned. Verify it against the accompanying SHA-256
checksum before extracting it: sha256sum -c RustCode-v*-linux-x86_64.tar.xz.sha256

Extract the entire archive into a directory you own and run ./rustcode
from the extracted folder. Optionally pass a file or project directory as
an argument. Keep the bundled plugins directory alongside the executable.

The app saves preferences to ~/.config/rustcode by default, runtime data to
~/.local/share/rustcode/data, and user plugins to ~/.local/share/rustcode/plugins.
XDG_CONFIG_HOME and XDG_DATA_HOME override these base paths. On supported
archives in a directory you own, each update requires confirmation. The
updater verifies the archive, keeps the current installation path and retains
at most one managed previous package for recovery. If the existing recovery
backup cannot be verified, the updater refuses to replace the current package.
Save your work and quit RustCode to apply an approved update. Start RustCode
from the usual location again; release notes appear once on the first launch
after a successful update.
For older archives such as v0.3.0, or if the directory cannot be updated safely,
verify the new tar.xz and manually install it in a directory you own.
Do not run RustCode with sudo to update it.

A graphical X11 or Wayland session and working graphics libraries are needed.
X11 requires libxkbcommon-x11-0. Opening a file/folder or using Save As needs
a working xdg-desktop-portal file chooser backend or zenity. Install a CJK
font (for example fonts-noto-cjk) for Japanese text.
For a VM with graphics errors, try:
    LIBGL_ALWAYS_SOFTWARE=1 WGPU_BACKEND=opengl ./rustcode
Use xdg-utils for opening the file manager. Git integration requires git.
External plugins require their own interpreter. Run uses the declared interpreter
for executable .sh scripts, and /bin/sh for non-executable .sh files. Each Run
uses a fresh shell rather than typing a command into a live session.

## 日本語

Ubuntu Desktop 24.04、Debian 13 などの x86_64 向けプレビューです
（glibc 2.39 以上）。フォルダーごと展開し、デスクトップ上の端末で
./rustcode を実行してください。Rust の導入や管理者権限は不要です。
対応アーカイブ版では更新ごとに確認します。検証後に現在と同じ場所へ新版を適用し、復旧用に管理する直前のパッケージは一つまでです。復旧用バックアップを確認できない場合は置き換えを中止します。作業を保存して終了し、普段と同じ場所から起動してください。更新後の初回起動時に変更履歴を一度だけ表示します。
旧版（v0.3.0 など）や安全に更新できない配置では、新しい配布物を検証して自分が所有する場所に手動で展開してください。
X11 では libxkbcommon-x11-0 が必要です。
ファイル選択・別名保存には動作する xdg-desktop-portal のファイル選択バックエンド、または zenity を用意してください。
日本語表示には fonts-noto-cjk などの日本語フォントを推奨します。
