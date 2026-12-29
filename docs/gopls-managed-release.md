# Managed Go release companion

RustCode uses the official Go 1.27.5 SDK and a reproducibly built gopls v0.24.0
companion. The Go project publishes gopls source/module checksums rather than
all corresponding standalone server binaries. The private release builder
uses the pinned upstream compiler, gopls module ZIP/go.mod sums, official Go
module proxy and checksum database; it includes the exact binary, normalized
build information and license/patent/notice texts. See
[gopls companion preparation](gopls-companion-preparation.md).

## One release workflow, no user-side compiler install

The normal tagged RustCode release workflow explicitly calls the reusable
Go companion workflow before building any core package. The Go builder
cross-builds four companions on Linux, verifies their independently reviewed
SHA-256 and byte-count pins and writes exact checksum sidecars. The core
Windows/Linux/macOS packaging jobs download that one Actions artifact and
bind their matching companion to the exact stable Cargo release tag.

The editor build script requires an actual companion archive at build time,
a production release profile, matching release and Cargo tags newer than
v1.0.1, the correct target filename, byte count and SHA-256. It emits the
availability gate in the private Cargo OUT_DIR. An ordinary build, main/PR
CI, or the already published v1.0.1 cannot advertise a nonexistent companion.
A mismatched or absent requested companion fails the build, rather than
enabling a misleading offer.

The existing draft release job attaches the four exact companion archives and
their four checksum files alongside the existing core packages, after
independent verification against checked-in pins. Missing, modified or extra
ZIP assets fail before draft creation. A draft is still not a public release:
publish only the complete verified release. No additional manual asset
attachment is required. This does not expand the exact core archive member
list or change the existing archive update format.

A manual run of the companion preparation workflow builds Actions artifacts
only; it does not publish or enable a normal editor build.

## Private automatic setup

When enabled in a real published release, Go appears with the other available
providers in the initial selected setup. The user reviews the total once and
consents; downloads run in the existing cancellable background queue. Each
target uses the pinned official SDK and the matching RustCode companion.
Transfer is approximately 110–119 MiB; total installed SDK/server payload
approximately 275–279 MiB, before private project caches. Allow at least
350 MiB temporary space for verified staging, plus project-dependent cache
space. All SDK/companion archive paths are fixed generated regular-file
offsets, never interpreted as extraction destinations. Full archive and
individual payload hashes, private filesystem ownership, exact directory
trees, and safe no-replace publication are checked.

The SDK and gopls run from versioned RustCode-private directories. Mutable
GOPATH/module/compiler/gopls cache/temp/config/home are separate private state.
The validated private SDK bin is placed first on the LSP process PATH, never
added to the system PATH. GOROOT, GOTOOLCHAIN=local, GOENV=off, the official
module proxy and checksum database are set; inherited Go executable
wrappers/toolchain override variables are removed. The private telemetry mode
file is pinned to off. Setup itself does not execute go install or any
project code. The server is launched only for an explicitly trusted workspace;
subsequent Go project module downloads can use the official proxy, which is
normal Go analysis behavior. Direct VCS fallback, automatic newer toolchain
download and private-module credential/environment override are disabled in
the managed default. Projects needing custom private-module policy, an
external compiler for CGO, or platform SDK require a separately configured
environment; those are not OS tools silently installed by RustCode.

An installed valid private Go version can continue to run offline in a later
developer build even if a new download offer is disabled. Damaged or partial
managed versions are not silently substituted with a PATH executable; close
RustCode and move only that version directory to private backup before
retrying. The SDK can remain and be reused if the separately installed gopls
download fails. No automatic delete or overwrite of user files occurs.

## Validation scope

Actual four official SDK archives and four locally built companion ZIPs were
authenticated and enumerated into exact text pins. Each SDK manifest contains
15,674 regular files. The RustCode app includes only its matching target
manifest at compile time, without parsing the full pin table or hashing SDK
files during ordinary startup discovery. Explicit setup status verification
and managed server launch validate the exact tree in worker threads.

The Go and gopls Mach-O load commands require macOS 13.0 and both Windows PE
headers specify x64 / Windows 10.0. RustCode's macOS 14+ and Windows 10+
platform minimums are therefore not raised. Linux actual installation and
native protocol are tested; Windows and both macOS target runtimes remain
native-verification requirements before claiming those execution paths tested.
