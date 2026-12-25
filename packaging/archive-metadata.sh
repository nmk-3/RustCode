#!/usr/bin/env bash
# Write archive-only metadata into a new package staging directory.
set -euo pipefail
version=$1 kind=$2 dest=$3
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || exit 1
case "$kind" in linux-x86_64|macos-arm64|macos-x86_64) ;; *) exit 1 ;; esac
awk -v heading="## v$version" '
    { sub(/\r$/, "") }
    /^## / {
        sub(/[[:blank:]]+$/, "")
        current = ($0 == heading)
        if (current) sections++
        next
    }
    current && /^[[:space:]]*$/ { if (have_text) blanks++; next }
    current { while (blanks > 0) { print ""; blanks-- }; print; have_text = 1 }
    END { if (sections != 1 || !have_text) exit 1 }
' CHANGELOG.md > "$dest/RELEASE_NOTES.md" || {
    echo "Expected one nonempty release section for v$version in CHANGELOG.md." >&2
    exit 1
}
if (( $(wc -c < "$dest/RELEASE_NOTES.md") > 65536 )); then
    echo "Archive release notes exceed the updater's 64 KiB limit." >&2
    exit 1
fi
printf '{"version":"%s","kind":"%s"}\n' "$version" "$kind" > "$dest/rustcode-archive.json"
