#!/usr/bin/env bash
set -euo pipefail
# A build user's collaborative umask must never grant write access to
# distributed stock. This only changes the packaging process and its children.
umask 022
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd -P)"
cd "$root"
if [[ $(uname -s) != Linux || $(uname -m) != x86_64 ]]; then
    echo 'Build the Linux archive on a Linux x86_64 machine.' >&2
    exit 1
fi
version=$(sed -n 's/^version = "\([0-9][0-9.]*\)"$/\1/p' editor/Cargo.toml)
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo 'Expected one stable Cargo version.' >&2; exit 1; }
if [[ -n ${RUSTCODE_RELEASE_TAG:-} && $RUSTCODE_RELEASE_TAG != "v$version" ]]; then
    echo "Tag does not match editor/Cargo.toml (expected v$version)." >&2
    exit 1
fi
target=x86_64-unknown-linux-gnu
out=${1:-dist}
mkdir -p -- "$out"
out="$(cd -- "$out" && pwd -P)"
stage=$(mktemp -d "$out/.rustcode-linux.XXXXXXXX")
trap 'rm -r -- "$stage"' EXIT
name="RustCode-v$version-linux-x86_64"
dir="$stage/$name"
mkdir -- "$dir"
target_dir=$(realpath -m -- "${CARGO_TARGET_DIR:-$root/editor/target}")
export CARGO_TARGET_DIR="$target_dir"
export CARGO_PROFILE_RELEASE_STRIP=symbols
# Keep the checkout path (including spaces) in one rustc argument. Cargo gives
# the already-encoded setting precedence over the whitespace-delimited one.
if [[ ! -v CARGO_ENCODED_RUSTFLAGS ]]; then
    prior_flags=()
    read -r -a prior_flags <<< "${RUSTFLAGS:-}"
    printf -v old_flags '%s\x1f' "${prior_flags[@]}"
    CARGO_ENCODED_RUSTFLAGS=${old_flags%$'\x1f'}
fi
export CARGO_ENCODED_RUSTFLAGS="${CARGO_ENCODED_RUSTFLAGS:+${CARGO_ENCODED_RUSTFLAGS}$'\x1f'}--remap-path-prefix=$root=/rustcode"
cargo build --release --locked --manifest-path editor/Cargo.toml --target "$target" --bin rustcode
install -m 0755 -- "$target_dir/$target/release/rustcode" "$dir/rustcode"
versions=$(readelf --version-info "$dir/rustcode")
glibc=$(grep -oE 'GLIBC_[0-9]+(\.[0-9]+)+' <<<"$versions" | sort -Vu | tail -n 1)
if [[ $(printf '%s\n' "$glibc" GLIBC_2.39 | sort -Vu | tail -n 1) != GLIBC_2.39 ]]; then
    echo "Binary requires $glibc; build on Ubuntu 24.04 or a compatible Linux toolchain." >&2
    exit 1
fi
declare -A packs=(
    [chinese-simplified]=zh-CN [chinese-traditional]=zh-TW
    [french]=fr [german]=de [japanese]=ja [korean]=ko
    [portuguese-brazil]=pt-BR [russian]=ru [spanish]=es
)
for pack in "${!packs[@]}"; do
    src="plugins/$pack-language-pack"
    dst="$dir/$src"
    install -d -m 0755 -- "$dst/i18n"
    install -m 0644 -- "$src/README.md" "$src/plugin.toml" "$dst/"
    install -m 0644 -- "$src/i18n/${packs[$pack]}.json" "$dst/i18n/"
done
install -m 0644 -- LICENSE PLUGINS.md "$dir/"
install -d -m 0755 -- "$dir/docs"
install -m 0644 -- docs/plugins-ui.md docs/plugins-process.md "$dir/docs/"
install -m 0644 -- packaging/linux/README.md "$dir/README.md"
bash packaging/archive-metadata.sh "$version" "linux-x86_64" "$dir"
(cd editor && cargo run --quiet --release --locked --target "$target" --example notices -- "$dir/THIRD-PARTY-NOTICES.txt" "$target")
# The staging directory contains only packaging-owned files. Exclude the
# separately validated marker and the checksum output itself.
(cd "$dir" &&
    find . -type f ! -path './rustcode-archive.json' ! -path './rustcode-payload.sha256' -printf '%P\0' |
    LC_ALL=C sort -z |
    xargs -0 -r sha256sum --binary -- |
    sed 's/^\([0-9a-f]\{64\}\) \*/\1  /' > rustcode-payload.sha256
)
(( $(wc -c < "$dir/rustcode-payload.sha256") <= 16384 )) || {
    echo "Archive payload manifest exceeds the updater's 16 KiB limit." >&2
    exit 1
}
tar -C "$stage" --sort=name --owner=0 --group=0 --numeric-owner -cf - "$name" |
    xz -6 -T1 > "$stage/$name.tar.xz"
xz -t "$stage/$name.tar.xz"
(cd "$stage" && sha256sum "$name.tar.xz" > "$name.tar.xz.sha256")
mv -- "$stage/$name.tar.xz" "$stage/$name.tar.xz.sha256" "$out/"
printf '%s\n' "$out/$name.tar.xz"
