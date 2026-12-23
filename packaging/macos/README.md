# RustCode macOS preview (development)

This preview is experimental. The regular Windows and Linux release packages are unchanged.
Build on a native Apple Silicon (arm64) or Intel (x86_64) Mac using stable Rust,
Xcode Command Line Tools, Git, Python 3 and Node.js. From the checkout root:

```sh
bash packaging/macos/package.sh
```

The result is an architecture-specific preview ZIP and SHA-256 sidecar in `dist/`.
Check the digest with `shasum -a 256 -c <file>.sha256`, extract the full bundle and test
`RustCode.app` on a Mac with macOS 14 or newer. The minimum deployment target is
a build choice, not a verified claim of support on all 14+ systems.
The bundle is ad-hoc signed, not Developer ID signed or notarized. Gatekeeper
may prevent launching it after download. Do not disable system security; official
distribution requires signing and notarization or a trusted local build.

Settings and plugins are stored separately from the application in
`~/Library/Application Support/RustCode/{config,data,plugins}`. An explicit
`RUSTCODE_HOME` selects a portable root, as on Linux. The language packs are read
from the application bundle's Resources folder. Linux/Windows release tags and
automatic updates are not affected. This preview does not auto-update.

The terminal uses the user's absolute executable SHELL, falling back to zsh,
bash or sh. Run/build/test starts a separate /bin/sh process. The POSIX Job
implementation cleans up owned process groups during normal shutdown but macOS
does not have the Linux PR_SET_PDEATHSIG guarantee on forced app termination.
Do not assume detached descendants are stopped.

Existing files with extended attributes, file flags, special permission bits,
or a non-plain ACL are conservatively refused for replacement until
metadata-preserving save has been tested.
Explorer rename uses an exclusive, non-overwriting operation on macOS.
A volume that rejects an equivalent-name rename may still report an error;
the editor does not fall back to an overwriting rename. Ambiguous hard-link
aliases are not automatically remapped when an Explorer entry is moved.
Mac-specific shortcut labels, native file-dialog behavior, font faces, IME,
clipboard and app launch still require testing on macOS. The CI build checks
source and packaging but does not establish physical desktop compatibility.
