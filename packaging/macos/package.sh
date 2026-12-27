#!/usr/bin/env bash
# Produce an official native, ad-hoc-signed macOS bundle for the host architecture.
set -euo pipefail
# Match the archive updater's stock permissions, independently of login umask.
umask 022
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd -P)"
cd "$root"
if [[ $(uname -s) != Darwin ]]; then
    echo 'Build the macOS bundle on macOS.' >&2
    exit 1
fi
case "$(uname -m)" in
    arm64) arch=arm64; target=aarch64-apple-darwin ;;
    x86_64) arch=x86_64; target=x86_64-apple-darwin ;;
    *) echo 'Unsupported Mac architecture.' >&2; exit 1 ;;
esac
# Do not accidentally build an Intel package under Rosetta on Apple Silicon.
if [[ "$arch" == x86_64 && $(sysctl -in sysctl.proc_translated 2>/dev/null || true) == 1 ]]; then
    echo 'Use a native shell on the matching Mac architecture.' >&2
    exit 1
fi
version=$(sed -n 's/^version = "\([0-9][0-9.]*\)"$/\1/p' editor/Cargo.toml)
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo 'Expected one stable Cargo version.' >&2; exit 1; }
if [[ -n ${RUSTCODE_RELEASE_TAG:-} && $RUSTCODE_RELEASE_TAG != "v$version" ]]; then
    echo "Tag does not match editor/Cargo.toml (expected v$version)." >&2
    exit 1
fi
out=${1:-dist}
mkdir -p -- "$out"
out="$(cd -- "$out" && pwd -P)"
stage=$(mktemp -d "$out/.rustcode-macos.XXXXXXXX")
trap 'rm -r -- "$stage"' EXIT
app="$stage/RustCode.app"
resources="$app/Contents/Resources"
mkdir -p "$app/Contents/MacOS" "$resources/docs"
target_dir=${CARGO_TARGET_DIR:-$root/editor/target}
mkdir -p -- "$target_dir"
export CARGO_TARGET_DIR="$(cd -- "$target_dir" && pwd -P)"
export MACOSX_DEPLOYMENT_TARGET=14.0
export CARGO_PROFILE_RELEASE_STRIP=symbols
# Avoid embedding the checkout's absolute path in the distributed binary.
if [[ ! ${CARGO_ENCODED_RUSTFLAGS+x} ]]; then
    CARGO_ENCODED_RUSTFLAGS=''
    if [[ -n ${RUSTFLAGS:-} ]]; then
        read -r -a prior_flags <<< "$RUSTFLAGS"
        printf -v old_flags '%s\x1f' "${prior_flags[@]}"
        CARGO_ENCODED_RUSTFLAGS=${old_flags%$'\x1f'}
    fi
fi
export CARGO_ENCODED_RUSTFLAGS="${CARGO_ENCODED_RUSTFLAGS:+${CARGO_ENCODED_RUSTFLAGS}$'\x1f'}--remap-path-prefix=$root=/rustcode"
cargo build --release --locked --manifest-path editor/Cargo.toml --target "$target" --bin rustcode
install -m 0755 "$CARGO_TARGET_DIR/$target/release/rustcode" "$app/Contents/MacOS/rustcode"
for pair in chinese-simplified:zh-CN chinese-traditional:zh-TW french:fr german:de japanese:ja korean:ko portuguese-brazil:pt-BR russian:ru spanish:es; do
    pack=${pair%:*}
    lang=${pair#*:}
    src="plugins/$pack-language-pack"
    dst="$resources/$src"
    install -d -m 0755 "$dst/i18n"
    install -m 0644 "$src/README.md" "$src/plugin.toml" "$dst/"
    install -m 0644 "$src/i18n/$lang.json" "$dst/i18n/"
done
install -m 0644 LICENSE PLUGINS.md "$resources/"
install -m 0644 editor/assets/rustcode.icns "$resources/rustcode.icns"
install -m 0644 docs/plugins-ui.md docs/plugins-process.md "$resources/docs/"
install -m 0644 packaging/macos/README.md "$resources/README.md"
bash packaging/archive-metadata.sh "$version" "macos-$arch" "$resources"
(cd editor && cargo run --quiet --release --locked --target "$target" --example notices -- "$resources/THIRD-PARTY-NOTICES.txt" "$target")
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key><string>io.github.nmk-3.RustCode</string>
    <key>CFBundleName</key><string>RustCode</string>
    <key>CFBundleDisplayName</key><string>RustCode</string>
    <key>CFBundleExecutable</key><string>rustcode</string>
    <key>CFBundleIconFile</key><string>rustcode.icns</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>$version</string>
    <key>CFBundleVersion</key><string>$version</string>
    <key>CFBundleDocumentTypes</key>
    <array>
        <dict>
            <key>CFBundleTypeName</key><string>Text and Source Documents</string>
            <key>CFBundleTypeRole</key><string>Editor</string>
            <key>LSHandlerRank</key><string>Alternate</string>
            <key>LSItemContentTypes</key>
            <array>
                <string>public.plain-text</string>
                <string>public.source-code</string>
                <string>public.json</string>
                <string>public.xml</string>
                <string>net.daringfireball.markdown</string>
            </array>
        </dict>
    </array>
    <key>LSMinimumSystemVersion</key><string>14.0</string>
    <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
plutil -lint "$app/Contents/Info.plist"
# This is ad-hoc signing, not Developer ID signing or notarization.
codesign --force --sign - --timestamp=none "$app"
codesign --verify --strict "$app"
name="RustCode-v$version-macos-$arch-preview.zip"
# Ship only the signed bundle's ordinary files and directories, not host
# resource-fork sidecars (__MACOSX). Keep executable permissions in the ZIP.
(cd "$stage" && /usr/bin/zip -q -X -r "$name" RustCode.app)
(cd "$stage" && shasum -a 256 "$name" > "$name.sha256")
mv -- "$stage/$name" "$stage/$name.sha256" "$out/"
printf '%s\n' "$out/$name"
