# Language server setup

Windows Setup offers **Review and download supported language servers after
installation** on its Additional Tasks page (selected by default). It opens
RustCode's one-time setup screen in the original non-elevated user. Silent
installs and silent upgrades never launch the screen or download LSPs.
On Linux/macOS portable first launch, the same screen appears on Welcome.
Directly opening a file or restoring an existing workspace is not interrupted.
Open **Run → Language Server Setup** or **Language Server: Setup** in the
command palette to use it at any time.

The setup screen checks local executable discovery without a network request.
Select the available providers and review the upper-bound download total;
verified shared asset URLs are counted once. Select **Install selected** to
give consent to the listed pinned packages. Each provider can also be reviewed
and installed individually, with the exact publisher, release, asset(s), SHA-256
and prerequisite. **Skip for now** saves your choice and downloads nothing.
A failed provider does not block other independent providers. You can cancel
the remaining queue or select **Continue editing**; the approved worker keeps
running in the background. Reopen the setup screen to check progress or retry.
Only eligible, verified providers have an install option. A missing OS SDK,
runtime or unsupported architecture is shown as a manual setup rather than
silently installing system tools. Found on system means discovered; it does
not guarantee a server can initialize.

Rust's managed server is pinned to the official
[rust-lang/rust-analyzer release of 2026-12-28](https://github.com/rust-lang/rust-analyzer/releases/tag/2026-12-28)
on Windows x64/MSVC, Linux x64/GNU, and macOS 15+ (Intel and Apple Silicon).
On macOS 14, the verified
[2026-10-05 release](https://github.com/rust-lang/rust-analyzer/releases/tag/2026-10-05)
is used because its actual Mach-O minimum OS version is 14.0. Rust and the
standard library source remain separate prerequisites. See the
[official installation documentation](https://rust-analyzer.github.io/book/installation.html).

RustCode retains exact official HTTPS URLs and pinned compressed and
uncompressed SHA-256/size, bounded streaming writes, private staging and
atomic no-replace publication. A nonblocking identity-checked private lease
prevents overlapping installations. No shell instructions, global PATH
changes, system package managers, elevated setup or workspace-supplied
URLs are used. Managed payloads are verified before actual launch. The
existing workspace-trust check remains mandatory; setup itself never
starts a language server in an untrusted workspace. Private mutable
provider state is separate from verified immutable package trees.

Managed downloads are stored in a verified private
`language-servers` directory beneath RustCode's user-data location
(Windows: `%USERPROFILE%/AppData/Local/RustCode`). Versioned directories
contain only managed payloads. Existing valid versions are idempotent;
a failed or cancelled operation discards its staging and does not replace
or delete another installed version. If an existing version is corrupt,
close RustCode and move that specific version directory to a private backup
before retrying. Do not remove your settings, project files or unrelated
tools. Managed directories may be removed manually when no RustCode process
is running. Unsupported storage configurations fail closed.

## Managed provider availability

- Rust: pinned rust-analyzer (Windows x64, Linux GNU x64, macOS Intel/Apple Silicon;
  Sonoma uses a compatible older pinned release). A project Rust toolchain remains required.
- Python, JavaScript/TypeScript, HTML, CSS, JSON and Bash: pinned Node.js runtime
  and reviewed server/dependency manifests; no system npm or Node installation.
  HTML/CSS/JSON share one provider, and all Node servers share one private runtime.
  Bash project tooling and Python project interpreters may still be external.
- C/C++ and Lua: pinned clangd and LuaLS native releases. C/C++ project SDK and
  compilation configuration are separate prerequisites.
- Java: Eclipse JDT LS with pinned private Corretto JDK.
- C#: csharp-ls with pinned private .NET SDK and app-owned CLI/NuGet cache state.
  macOS availability follows the matching upstream SDK minimum OS.
- PHP: pinned native PHPantom (all four architecture targets); no PHP runtime
  needed for language analysis. Trusted project-configured tools may need PHP.
  Existing externally installed Phpactor is discovered when managed PHP is absent.
- Kotlin: official standalone JetBrains Kotlin LSP with bundled JBR, enabled for
  Linux x64 and Apple Silicon macOS after native private-state/launch/cleanup
  verification. Windows x64 and Intel Mac are offered only in a new matching release after
  their respective target-native hosted Kotlin review passes; ordinary builds
  on those targets retain external setup. Allow approximately 1.6 GB transient installer space.
- Swift: official signed Swift 6.4.4 private toolchain and SourceKit-LSP for
  Ubuntu 24.04 x64 with the required native runtime libraries; macOS and
  Windows use external platform SDK/toolchain setup. On macOS an already
  selected, trusted Apple-signed Xcode/Command Line Tools installation is
  detected if SourceKit-LSP is not available on PATH; no installation is requested. Allow over 4.9 GB transient
  space (approximately 3.72 GB installed).
- Go: release-gated pinned private Go SDK and gopls companion; availability
  requires a new complete verified public RustCode release. See
  [managed Go release](gopls-managed-release.md). Existing external Go/gopls
  discovery is unchanged when no managed candidate exists.
- Ruby: reviewed Ruby LSP package. Matching new Linux x64, Windows x64, Apple Silicon and Intel Mac releases can
  ship exact, release-gated native Ruby 3.4.13 companions and corresponding-source
  archives; Windows and macOS companions require successful same-tag hosted
  native ABI and LSP review. Intel Mac and Windows native verification are not
  yet established, and the Mac runner-specific source build must pass review.
  In ordinary local builds and on unsupported targets a compatible external
  runtime remains required. See the [managed interpreter runtime
  design](managed-interpreter-runtime-build.md). No system package installer
  is executed.

The setup screen estimates conservative temporary disk space for all selected
providers, counting shared Node runtime once. This includes the largest
simultaneous compressed archive and an allowance for filesystem metadata.
The estimate assumes a new installation; existing reusable packages can
reduce actual usage. Before an approved download begins RustCode checks the
available bytes on the actual private data volume, and insufficient space
fails safely. This is not a disk reservation: later storage errors still
discard unsuccessful staging. Project analysis can subsequently download
dependencies or create build/cache files in an explicitly trusted workspace;
setup itself does not run project code. A managed entry is independently
verified once on explicit manager status scan and again before launch;
ordinary discovery only locates safe fixed private paths for large trees.

This setup does not enlarge RustCode's core archive member list. Its
Windows Setup archives, Linux tar.xz and signed Mac ZIP remain compatible
with the existing exact-layout update mechanism. Provider installs and
updates happen separately in private user storage.

The Rust release API asset metadata was retrieved from
`https://api.github.com/repos/rust-lang/rust-analyzer/releases/tags/2026-12-28`
and `https://api.github.com/repos/rust-lang/rust-analyzer/releases/tags/2026-10-05`.
All selected archive digests were compared with actual downloads. The
unpacked executable hashes and fixed Windows ZIP executable range were
derived from the SHA-pinned assets; no archive path or debug PDB is installed.
Other providers extend the compiled registry with independently reviewed
pinned assets and exact file manifests.
