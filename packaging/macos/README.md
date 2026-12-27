# RustCode for macOS

From v0.3.2, [GitHub Releases](https://github.com/nmk-3/RustCode/releases) provides the stable Apple Silicon build alongside the Windows and Linux packages. [v0.3.3](https://github.com/nmk-3/RustCode/releases/tag/v0.3.3) was the final Intel preview; later official releases are Apple Silicon only.

| About This Mac | Download |
| --- | --- |
| Apple Silicon (M-series chip) | `RustCode-v0.3.4-macos-arm64-preview.zip` |

Download the `.sha256` file with the same name as your ZIP. This is a native arm64 package, not a Universal binary. It retains the historical `-preview.zip` filename for compatibility with existing automatic updates; this does not indicate preview status for Apple Silicon. Intel cannot run this archive. Existing Intel releases through v0.3.3 remain available unchanged; there are no future official Intel updates. Old Intel clients may report an update verification failure once the exact Intel asset is absent.

## Build from source

Build the official package on a native Apple Silicon (`arm64`) Mac (not a translated Rosetta shell) using stable Rust, Xcode Command Line Tools, Git, Python 3, and Node.js. From the checkout root:

```sh
bash packaging/macos/package.sh
```

This creates the Apple Silicon ZIP and `.sha256` sidecar in `dist/`. The official script rejects Intel hosts. An Intel user may still try compiling the source directly with Cargo, but such a build is unsupported, untested and not an official distribution. From the download directory, verify the digest before extracting:

```sh
shasum -a 256 -c RustCode-v0.3.4-macos-arm64-preview.zip.sha256
```

(Adjust the version for later releases.) Extract the full bundle and test `RustCode.app` on macOS 14 or newer. The minimum deployment target is a build choice, not a verified claim of support on every macOS 14+ system. The bundle is ad-hoc signed, not Developer ID signed or notarized, so Gatekeeper may prevent launching a downloaded copy. Leave Gatekeeper enabled; a trusted local build is an alternative to the prebuilt distribution.

## Storage and updates

- **Data locations:** Settings, runtime data, and user plugins are stored in `~/Library/Application Support/RustCode/{config,data,plugins}`. Setting `RUSTCODE_HOME` selects a portable root, as on Linux. Bundled language packs live in `RustCode.app/Contents/Resources/plugins`.
- **Confirmed archive updates:** On supported archives in a folder you own, each update asks for confirmation. The updater verifies the new archive, retains the existing application path, and keeps at most one managed previous bundle for recovery. It refuses to replace the current bundle if an existing recovery backup cannot be verified. Save your work and quit RustCode to apply an approved update, then open the usual app again to see that version's release notes once.
- **Manual updates:** Automatic updates require a supported safe location below your home directory; /Applications is not eligible. On affected macOS versions, v0.3.2 and v0.3.3 may reject a valid archive during update verification. In those cases, for older archives such as v0.3.0, read-only bundles, or locations macOS cannot safely update, quit RustCode, verify the matching Apple Silicon ZIP, and install it manually in a writable location. Leave Gatekeeper enabled; administrator privileges are not needed to update a user-owned copy.

## Notes and limitations

- **Terminal and processes:** The integrated terminal uses the user's absolute executable `SHELL`, falling back to `zsh`, `bash`, or `sh`. Run/build/test starts a separate `/bin/sh` process. The POSIX Job implementation cleans up owned process groups during normal shutdown, but macOS does not have Linux's `PR_SET_PDEATHSIG` guarantee on forced app termination, and detached descendants are not guaranteed to stop.
- **File metadata on save:** When replacing an existing file, RustCode copies and verifies ordinary user extended attributes, quarantine, FinderInfo, last-use metadata, Finder tags, bounded resource forks, and the hidden/no-dump flags (up to 1 MiB total attribute values per file). Compatible UTF-8 TextEncoding declarations are also preserved when saving UTF-8 (including UTF-8 BOM). Incompatible declarations, an uncopyable attribute, system-managed metadata, a non-plain ACL, or protected flags/mode cause a safe refusal rather than a stripped replacement; Save As to a new file is an option.
- **File renaming:** Explorer rename uses an exclusive, non-overwriting operation (`renamex_np`) on macOS. A volume that rejects an equivalent-name rename may still report an error rather than overwriting; ambiguous hard-link aliases are not automatically remapped when an Explorer entry is moved.
- **Verification status:** Apple Silicon has been exercised in an ARM64 macOS virtual machine. Intel's last official release is v0.3.3 and subsequent releases do not run Intel CI or publish Intel packages. Not all macOS versions, hardware, or update paths have been verified. CI verifies source and packaging, not physical desktop compatibility.

## Verify Finder document opening on a Mac

Use a newly built, trusted local bundle and a fresh test directory. Quit any earlier RustCode session normally, saving your work first. Set `app` to the absolute path of the extracted `RustCode.app` bundle, then run in Terminal:

```sh
d="$(mktemp -d)"
printf 'cold-file-marker\n' > "$d/日本語 cold.txt"
printf 'warm-file-marker\n' > "$d/warm file.rs"
open -a "$app" "$d/日本語 cold.txt"
```

Check that **日本語 cold.txt** is the selected tab and the editor shows `cold-file-marker` (launching a process alone does not pass this check). Leave the app open, edit the first scratch file without saving, then run:

```sh
open -a "$app" "$d/warm file.rs"
open -a "$app" "$d/日本語 cold.txt"
```

Check that the second tab appears in the same window and that returning to the first selects the existing tab without duplicating it or discarding edits. Repeat with both files in one `open -a` call and with Finder's **Open With**. If a confirmation is already open, its target should stay unchanged and the file request should be processed after dismissal. Also try opening a file while the app is hidden or minimized. No workspace trust should be granted.
