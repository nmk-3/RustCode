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
XDG_CONFIG_HOME and XDG_DATA_HOME override these base paths. To update, extract
the new archive into a separate directory. Linux auto-update and system
installation are not included.

A graphical X11 or Wayland session and working graphics libraries are needed.
For a VM with graphics errors, try:
    LIBGL_ALWAYS_SOFTWARE=1 WGPU_BACKEND=opengl ./rustcode
Use xdg-utils for opening the file manager. Git integration requires git.
External plugins require their own interpreter.

## 日本語

Ubuntu Desktop 24.04、Debian 13 などの x86_64 向けプレビューです
（glibc 2.39 以上）。フォルダーごと展開し、デスクトップ上の端末で
./rustcode を実行してください。Rust の導入や管理者権限は不要です。
Linux版には自動更新やインストーラーはありません。
