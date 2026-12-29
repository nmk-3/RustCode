# Managed Ruby interpreter companion review

**Linux x86_64:** actual candidate runtime is 3.4.13, 41,557,666 bytes, SHA-256
`e6369ce0913e27ef42196adb3d5e2505ad1a2b4bf34d2af9643f6be11d75d6db`.
2,535 regular pinned files, 76,943,264 file bytes expanded, no symlinks.
Two independent repacks produced byte-identical archive and manifest.
The companion includes six private Ubuntu native libraries (GMP, crypt,
YAML, ffi, OpenSSL and zlib); only glibc and its system loader remain
platform prerequisites. Signed Ubuntu binary/source indexes and each exact
binary/source package hash were independently verified. The paired original
source/build/notice package is 36,729,932 bytes, SHA-256
`63f448df6e4ef5bbb3b698d92a750888489e706059b1a8d7dd28200b8cff0f02`.
The release workflow must attach both runtime and corresponding source with
their checked sidecars; any failure aborts release preparation.

The exact Ruby interpreter was relocated to a private path containing spaces,
started with the pinned stdlib search paths before Ruby VM initialization,
then every hostedtoolcache load path was removed before rubygems/Bundler.
Native Prism 1.5.3, RBS 3.8.0, logger 1.6.4, Bundler 2.6.9, OpenSSL and
Fiddle passed. Actual pinned Ruby LSP 0.26.11 initialized, returned Greeter
and hello document symbols, exited normally, and did not evaluate a workspace
Gemfile sentinel or install a project bundle. All runtime and frozen bundle
files retained their exact hashes. No system Ruby or package installs.

**Windows x86_64 (review only, disabled):** official RubyInstaller portable
3.4.13-1 7z SHA-256
`228d698c2311dee6207017634faac64a07b7208cdc7a6a50972c4b19d9153a42`. The
build-time repacker uses Ubuntu's libarchive, not an end-user decoder,
silent installer, shell, DevKit, MSYS2 or ridk. It emits regular files only,
preserving required Ruby DLLs/manifests, exact native gems and source notices.
Actual candidate `RustCode-Ruby-3.4.13-windows-x86_64-review.zip` is
13,990,976 bytes, SHA-256
`2b1bd11b0dcab44ac0cbd06d14bc573e6c30d6151b319b03cad3e5126c731d49`,
2,522 files, 40,973,634 file bytes expanded. Its independent file/ZIP-range
manifest and PE x64 headers were reviewed. Repack at
`packaging/lsp/pack-ruby-windows-review.py`; native test at
`scripts/lsp/smoke_ruby_windows_review.py`. It has **not** been launched on
Windows. Run the smoke script on a private hosted Windows runner with this
exact ZIP and manifest; then exercise actual frozen Ruby LSP initialize,
completion/documentSymbol, shutdown, no external Ruby, malicious project
Gemfile non-evaluation, no console windows, and unchanged runtime/bundle.
Review exact RubyInstaller source, MSYS2 UCRT64 dependency package versions,
native DLL license notices and complete corresponding source/build recipes
before any public workflow artifact or Release attachment; do not infer
that RubyInstaller's own BSD notice covers bundled GPL/LGPL libraries.
Windows target remains an installed-compatible-runtime option until these
gates and minimum supported Windows testing pass.

**macOS Apple Silicon / Intel (pending):** immutable hash pinning alone
cannot make the official Ruby-builder runner archives relocatable. Inspection
of the actual SHA-verified releases showed ~99 Mach-O Ruby native libraries
linking to hardcoded hostedtoolcache paths and Homebrew-specific dependencies.
Intel references OpenSSL 3 under /usr/local/opt; ARM references OpenSSL 4
under /opt/homebrew/opt. Do not run these archives as managed production
runtime, require Homebrew manually, or set broad DYLD fallback paths.
For a future native CI build, use verified Ruby 3.4.13 source and verified
native dependency sources listed in managed-interpreter-runtime-build.md.
Build on ARM64 and Intel target runners separately, deployment target 14.0,
`--enable-load-relative --disable-install-doc`, private compiler/staging prefix,
prefer static dependency libraries where feasible, preserve bundled native
Prism/RBS/logger/Bundler exact versions. Inspect all executable and dylib
load commands; accept only OS libraries or explicit app-private relative
install names; reject absolute build/Homebrew paths. If install-name rewrite
is unavoidable, regenerate ad-hoc signatures and prove actual moved-prefix
startup with spaces/Unicode and fresh private state before pinning bytes.
Gather source/notices before redistribution. No release offer until native
ABI, LSP protocol, exact tree, deployment target and provenance gates pass.

All companion archives are review artifacts, not publicly published assets.
The app's release-only Linux build gate checks the exact future Cargo tag and
actual reviewed archive hash; normal source/test builds expose no nonexistent
download URL. Windows/macOS remain explicitly conditional until independently
validated companion build and release metadata exist.

## Windows exact source closure follow-up

The Windows candidate was matched byte-for-byte against signed official
MSYS2 UCRT64 binaries: GMP 6.3.0-2 (LGPL/GPL), libffi 3.8.1-1 (MIT),
LibYAML 0.2.5-2 (MIT), OpenSSL 4.1.0-1 (Apache-2.0), libwinpthread
14.0.0.r598.ge3d18511f-1 (MIT and BSD-3-Clause, two identical copies),
and zlib 1.4-2 (Zlib). All nine DLL copies match. All six exact official
corresponding source archives contain original upstream source, build
recipes and patches; their detached signatures authenticate under the
MSYS2 official published packager key
`5F944B027F7FE2091985AA2EFA11531AA0AA7F57` (see msys2.org/dev/keyring/).
Exact source package version/size/hash and DLL file matches are in
`packaging/lsp/ruby-windows-msys2-provenance.json`.

The exact RubyInstaller release-tag source is commit
`5da6f5a83bc1a29559b43e7160516063488db3aa`; the release's bundled CA
certificate file matches its source byte-for-byte. The underlying Ruby
3.4.13-1 source recipe at `3dd5c6578df5df76dc370da6640b07a10558c6c2`
has PKGBUILD SHA-256 matching the signed RubyInstaller CI package
BUILDINFO, and the rbconfig.rb exactly matches the portable runtime.
The available same-version CI binary package was rebuilt after the
portable release, so core binary equality is not claimed. The source
bundle includes exact official Ruby source, RubyInstaller source and
corresponding Ruby package recipe/patches, MSYS2 source archives and
signatures, build metadata and full native license notices.

The deterministic paired candidate is:
- `RustCode-Ruby-3.4.13-windows-x86_64.zip`: 13,990,976 bytes,
  SHA-256 `2b1bd11b0dcab44ac0cbd06d14bc573e6c30d6151b319b03cad3e5126c731d49`
- `RustCode-Ruby-3.4.13-windows-x86_64-source.zip`: 138,466,978 bytes,
  SHA-256 `6cfe928ee1b1705f08c41085288df95bb7f96bcf2064a02a86704d564e89e672`

Both archives were rebuilt byte-identically. The review-only workflow
`.github/workflows/ruby-windows-companion-review.yml` can reproduce the
matching runtime/source pair and verifies the actual relocated Ruby LSP
on a native hosted Windows runner with a frozen 486-file bundle and
private process-tree Job. The workflow is not called by Release and
does not activate the compiled provider; runtime pins are review-only.
No native Windows pass is claimed until that test or an approved
equivalent private native test completes. No public release has occurred.

### Conditional Windows release gate (future tag only)

Ordinary builds expose no managed Windows Ruby download URL. The reusable
Windows workflow may be called for a new release only with the exact stable
Cargo tag greater than v1.0.1. The workflow runs both native hosted Windows
ABI/relocation and frozen Ruby LSP tests; after successful shutdown, empty
owned process job, unchanged exact trees and no workspace Gemfile execution,
it writes a native proof receipt bound to the exact tag and runtime/source/
manifest pins. A failed process startup, timeout, mutation, or test prevents
the receipt and fails the release dependency.

The package job must download Ruby-Windows-review-companion and
Ruby-Windows-native-proof from the successful same workflow run, verify
both archive size/hash/sidecars and the exact receipt, then set these
**absolute** inputs before the Windows release build:

- RUSTCODE_RELEASE_TAG, RUSTCODE_RUBY_COMPANION_TAG: exact new tag;
- RUSTCODE_RUBY_COMPANION_FILE: reviewed runtime ZIP;
- RUSTCODE_RUBY_COMPANION_SOURCE_FILE: matching source ZIP;
- RUSTCODE_RUBY_COMPANION_MANIFEST_FILE: checked exact manifest.json;
- RUSTCODE_RUBY_COMPANION_NATIVE_PROOF_FILE: native proof receipt.

The build helper verifies every file independently and checks the target
and release profile/tag before compiling the official same-tag URL. The
draft release job must again verify the native proof and matching paired
assets before attaching the runtime ZIP, source ZIP and both SHA sidecars.
No proof is claimed from the interrupted personal Windows tests. No
ordinary development build or old release automatically enables this
Windows runtime.
