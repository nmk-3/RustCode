#!/usr/bin/env bash
# Git Bash 用: D ドライブ内のツールチェーンで cargo を実行する。  例: bash scripts/check.sh build
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -W)"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
# このフォルダーに rustup/ があればそれを、なければインストール済みの Rust を使う
if [ -d "$ROOT/rustup/toolchains" ]; then
    export RUSTUP_HOME="$ROOT/rustup" CARGO_HOME="$ROOT/cargo"
    # 見つからないまま進むと PATH の先頭が空(= 今のフォルダー)になるので、ここで止める。
    BIN="$(cd "$ROOT/rustup/toolchains/stable-x86_64-pc-windows-msvc/bin" && pwd)" || exit 1
    export PATH="$BIN:$PATH"
fi
# 外部プロセス型プラグインのテストが Python / Node を使う。Git Bash の PATH にないときは、
# ふつうの場所を探して足す(なければ、そのテストは「飛ばします」と表示して終わる)。
add_tool() {
    command -v "$1" >/dev/null 2>&1 && "$1" --version >/dev/null 2>&1 && return 0
    local dir
    for dir in "${@:2}"; do
        if [ -x "$dir/$1.exe" ]; then PATH="$dir:$PATH"; return 0; fi
    done
    return 1
}
LOCAL="$(cygpath -u "${LOCALAPPDATA:-C:\\Users\\Default\\AppData\\Local}" 2>/dev/null)"
add_tool python "$LOCAL"/Python/pythoncore-*-64 "$LOCAL"/Programs/Python/Python3* || true
add_tool node "/c/Program Files/nodejs" "$(cygpath -u "${ProgramFiles:-C:\\Program Files}" 2>/dev/null)/nodejs" || true
export PATH
cd "$ROOT/editor" && cargo "${@:-check}"
