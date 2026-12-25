# RustCode macOS preview

Starting with v0.3.0, [GitHub Releases](https://github.com/nmk-3/RustCode/releases) includes two native Mac preview downloads alongside the Windows and Linux packages:

| About This Mac | Download |
| --- | --- |
| Apple Silicon (M-series chip) | `RustCode-v0.3.1-macos-arm64-preview.zip` |
| Intel processor | `RustCode-v0.3.1-macos-x86_64-preview.zip` |

Download the `.sha256` file with the same name as your ZIP. These are separate architecture-specific packages, not a Universal binary.

## Build from source
Build on a native Apple Silicon (arm64) or Intel (x86_64) Mac using stable Rust,
Xcode Command Line Tools, Git, Python 3 and Node.js. From the checkout root:

```sh
bash packaging/macos/package.sh
```

The result is an architecture-specific preview ZIP and SHA-256 sidecar in `dist/`.
From the download directory, check the digest with `shasum -a 256 -c RustCode-v0.3.1-macos-arm64-preview.zip.sha256` (Intel: replace `arm64` with `x86_64`; adjust the version for later releases), extract the full bundle and test
`RustCode.app` on a Mac with macOS 14 or newer. The minimum deployment target is
a build choice, not a verified claim of support on all 14+ systems.
The bundle is ad-hoc signed, not Developer ID signed or notarized. Gatekeeper
may prevent launching it after download. Leave Gatekeeper enabled; a trusted local
build is an alternative to the prebuilt preview.

Settings and plugins are stored separately from the application in
`~/Library/Application Support/RustCode/{config,data,plugins}`. An explicit
`RUSTCODE_HOME` selects a portable root, as on Linux. The language packs are read
from the application bundle's Resources folder. On supported archives in a
folder you own, each update requires confirmation. The updater verifies the
new archive, retains the existing application path, and keeps at most one
managed previous bundle for recovery. It refuses to replace the current
bundle if an existing recovery backup cannot be verified. Save your work and
quit RustCode to apply an approved update. Open the usual app again; release
notes appear once on the first launch after a successful update. For older archives such
as v0.3.0, read-only bundles, or if macOS cannot safely apply an update, quit
RustCode, verify the ZIP for your architecture, and install it manually in a
writable location. Leave Gatekeeper
enabled. You do not need administrator privileges to update a user-owned copy.

The terminal uses the user's absolute executable SHELL, falling back to zsh,
bash or sh. Run/build/test starts a separate /bin/sh process. The POSIX Job
implementation cleans up owned process groups during normal shutdown but macOS
does not have the Linux PR_SET_PDEATHSIG guarantee on forced app termination.
Do not assume detached descendants are stopped.

When replacing an existing file, the preview copies and checks ordinary user
extended attributes, quarantine, FinderInfo, last-use metadata, Finder tags,
bounded resource forks, and the hidden/no-dump flags. An uncopyable attribute,
system-managed metadata, a non-plain ACL, or protected flags/mode cause a safe
refusal, not a stripped replacement. Attribute values are limited to 1 MiB in
total per file. This avoids allocating unbounded memory during an ordinary save.
Explorer rename uses an exclusive, non-overwriting operation on macOS.
A volume that rejects an equivalent-name rename may still report an error;
the editor does not fall back to an overwriting rename. Ambiguous hard-link
aliases are not automatically remapped when an Explorer entry is moved.
Mac-specific shortcut labels, native file-dialog behavior, font faces, IME,
clipboard and app launch still require testing on macOS. The CI build checks
source and packaging but does not establish physical desktop compatibility.

### Verify Finder document opening on a Mac

Use the newly built, trusted local bundle and a fresh test directory. Quit any
earlier RustCode session normally, saving your work first. Set `app` to the
absolute path of the extracted bundle. From Terminal:

```sh
d="$(mktemp -d)"
printf 'cold-file-marker\n' > "$d/日本語 cold.txt"
printf 'warm-file-marker\n' > "$d/warm file.rs"
open -a "$app" "$d/日本語 cold.txt"
```

Check that **日本語 cold.txt** is the selected tab and the editor shows
`cold-file-marker`. Launching a process alone does not pass this check. Leave the
app open, edit the first scratch file without saving, then run:

```sh
open -a "$app" "$d/warm file.rs"
open -a "$app" "$d/日本語 cold.txt"
```

Check that the second tab appeared in the same window and that returning to
the first selects the existing tab without duplicating it or discarding edits.
Repeat with both files in one `open -a` call and with Finder's **Open With**.
If a confirmation is already open, its target should stay unchanged and the
file request should be processed after dismissal. Also try opening a file
when the app is hidden or minimized. No workspace trust should be granted.
