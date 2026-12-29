# Managed Ruby and PHP runtime companion assets (build design)

Status on 2026-12-29: the Ruby LSP and Phpactor server packages have pinned managed-provider implementations. A **relocatable interpreter companion asset has not yet been built or published**. This document defines the release-builder work required to make them self-contained instead of asking the user to install a compatible interpreter. Do not label these runtime assets available until all target-specific verification gates pass.

## Target matrix

| Target | Ruby LSP 0.26.11 | Phpactor 2026.11.22.0 |
|---|---|---|
| Windows 10/11 x64 | Repackage the pinned official RubyInstaller x64 7-Zip runtime in CI (not its DevKit); prove the native gems work, package into the pinned regular-file format. | **Unsupported natively.** Phpactor requires POSIX; PHP's Windows build does not offer that extension. WSL is explicitly not installed/enabled by RustCode. |
| Linux x86-64, glibc 2.39+ | Compile Ruby 3.4.13 from pinned source as a relocatable native interpreter; prebuilt Prism/RBS must be ABI-matched. | Compile PHP 8.4.29 CLI from pinned source with built-in required extensions. |
| macOS Intel, 14+ | Independent x86_64 Ruby build, minimum target macOS 14.0. | Independent x86_64 PHP CLI build, minimum target macOS 14.0. |
| macOS ARM64, 14+ | Independent arm64 Ruby build, minimum target macOS 14.0. | Independent arm64 PHP CLI build, minimum target macOS 14.0. |

The upstream [Ruby CI runtime builder](https://github.com/ruby/ruby-builder/releases/tag/ruby-3.4.13) publishes binaries intended for GitHub-hosted runner tool caches. [Its setup tool](https://github.com/ruby/setup-ruby#using-self-hosted-runners) explains the embedded installation prefix. The Ubuntu 24.04 x64 archive (41,688,814 bytes, SHA-256 `8e750fa27c5a8c6522a29e77b09f51dbde1853871d6e79d7f9b92419f1c6924b`) was verified; after moving to a private tree it could not find libruby or its standard library without test-only library paths. This is not an end-user relocatable package. [PHP upstream](https://www.php.net/faq.obtaining) distributes native prebuilt Windows binaries but does not provide portable Linux/macOS binaries.

## Candidate locked source inputs

The official release metadata and checksums below were checked; native dependency candidates are **not yet linked/tested**. Pin the release-builder image/toolchain and resolve any other native dependencies before enabling a build. No arbitrary user-time download, build shell, package manager, elevated installer, or implicit dependency resolution.

| Input | Official source/artifact | SHA-256 | License |
|---|---|---|---|
| Ruby 3.4.13 | [ruby-3.4.13.tar.xz](https://cache.ruby-lang.org/pub/ruby/3.4/ruby-3.4.13.tar.xz), 16,860,020 B ([release](https://www.ruby-lang.org/en/news/2026/11/18/ruby-3-4-13-released/)) | `6474dff9c02ea685fc44877a4807a27366bf109b176dad182108bb8c96d09589` | Ruby/BSD-2-Clause plus component notices |
| RubyInstaller 3.4.13-1 x64 | [portable 7z](https://github.com/oneclick/rubyinstaller2/releases/download/RubyInstaller-3.4.13-1/rubyinstaller-3.4.13-1-x64.7z), 16,051,693 B | `228d698c2311dee6207017634faac64a07b7208cdc7a6a50972c4b19d9153a42` | Retain all included RubyInstaller/runtime notices and source obligations |
| PHP 8.4.29 | [php-8.4.29.tar.xz](https://www.php.net/distributions/php-8.4.29.tar.xz) ([official metadata](https://www.php.net/releases/index.php?json&version=8.4&max=1)) | `f9b561a9990affaf48d0bec376a6b8c15c3324db0eac178b2a90a31bd285db47` | PHP/Zend and component licenses; retain [distribution notices](https://www.php.net/license/) |
| OpenSSL LTS 3.5.10 | [openssl-3.5.10.tar.gz](https://github.com/openssl/openssl/releases/download/openssl-3.5.10/openssl-3.5.10.tar.gz) | `809c73022dfbda5dc7c6c6908cb838d59cbbace61c02f4e6b5cbf0b3c456ca03` | Apache-2.0 |
| LibYAML 0.2.7 | [yaml-0.2.7.tar.gz](https://github.com/yaml/libyaml/releases/download/0.2.7/yaml-0.2.7.tar.gz) | `0c39256b8be0fc689f5c7bfdea1bc9f3fb1fd648468fd3cc6fd375e09ffb6f13` | MIT |
| Oniguruma 6.9.10 | [onig-6.9.10.tar.gz](https://github.com/kkos/oniguruma/releases/download/v6.9.10/onig-6.9.10.tar.gz) ([checksum](https://github.com/kkos/oniguruma/releases/download/v6.9.10/onig-6.9.10.tar.gz.sha256)) | `2a5cfc5ae259e4e97f86b68dfffc152cdaffe94e2060b770cb827238d769fc05` | BSD-2-Clause |
| zlib 1.4 | [zlib-1.4.tar.gz](https://github.com/madler/zlib/releases/download/v1.4/zlib-1.4.tar.gz) | `02dd159783677a749c04adbdd02b55b8a2bcc7e054f51b76b549199a916ad584` | Zlib |
| libffi 3.8.3 (only if enabled/required) | [libffi-3.8.3.tar.gz](https://github.com/libffi/libffi/releases/download/v3.8.3/libffi-3.8.3.tar.gz) | `ec4eced49619165c5a18a66b00a0a501250e74eb1b0e7b6547c8beabf95a98e2` | MIT |

RustCode's already-pinned server assets are Ruby LSP 0.26.11, language_server-protocol 3.17.0.6 (both MIT; total 273,408 B compressed), and Phpactor 2026.11.22.0 PHAR (4,816,289 B, MIT). Ruby 3.4.13 already ships Prism 1.5.3 (MIT), RBS 3.8.0 (BSD-2-Clause or Ruby), logger 1.6.4 and Bundler 2.6.9. These exact versions match the tested private frozen Gemfile.lock. RubyGems' source packages for Prism and RBS contain native extension build scripts; a missing extension is not equivalent to a ready gem. Phpactor's 53 locked production packages use MIT, Apache-2.0 and BSD-3-Clause; include their full notice text with the managed companion, not only license names.

Verify upstream signature/checksum authority, the archive digest and byte length, and every vendored source dependency. Record build image digest, compiler/SDK versions, source epoch, build flags, dependency closure, source distribution/redistribution details, and SBOM. Pin additional native dependencies (such as a separately bundled iconv or libxml2, if selected) and licenses before building; do not fetch unpinned dependencies in release jobs. Prefer platform-owned C library, iconv, system crypto/SDK where the fixed OS minimum guarantees ABI, or verified static dependencies built in CI; do not assume arbitrary system libraries are available on end-user devices.

## Proposed build steps (CI only; validate flags against pinned configure)

1. Establish a clean release job for each target architecture. Use Ubuntu 24.04 x64 Linux target, explicit macOS `MACOSX_DEPLOYMENT_TARGET=14.0`, the corresponding native architecture, and genuine Windows 10/11 x64 test runners. Freeze a build image/SDK/compiler/cache version and a private build/staging prefix. Verify all source tarballs before extraction. Disable network access after prefetching the locked source inputs.
2. Build selected native dependency libraries in the staging prefix using their pinned source. Static dependencies avoid loading unpinned Homebrew libraries or distro-specific libyaml/openssl/oniguruma at runtime. Keep native dependencies to what actual runtime tests require. Disable optional Ruby GMP acceleration if unnecessary (avoid additional libgmp ABI/license distribution). Do not use an arbitrary root-owned `make install`.
3. Ruby Unix candidate: use official Ruby configure's [`--enable-load-relative`](https://github.com/ruby/ruby/blob/v3_4_13/configure.ac), disable install docs and optional JITs when not needed; try a nonshared interpreter first. Illustrative flags:
   ```sh
   ./configure --prefix=/rustcode-runtime --enable-load-relative --disable-install-doc \
     --disable-shared --disable-yjit --without-gmp \
     --with-openssl-dir="$DEPS" --with-libyaml-dir="$DEPS" \
     --with-zlib-dir="$DEPS"
   make -j2
   make install DESTDIR="$STAGE"
   ```
   This is a proposed CI recipe: verify configure options on the exact source, check required extension availability, and adapt linking flags if needed. If shared Ruby is used, set relative Linux `$ORIGIN/../lib` or macOS `@loader_path`/rpath in the build artifact; do not use host-wide loader environment changes. Ensure native default/bundled gems required by the frozen LSP bundle are built in the staged tree. Preserve vendored stdlib/RBS/Prism with their exact gem metadata. Ship no compiler or DevKit. The Windows path repackages the verified upstream portable runtime only in CI and verifies the same gems; if missing, build matching ABI extensions in CI from sources, not on the user's machine.
4. PHP Unix candidate: compile CLI only, required extensions built in (not user-installed shared extensions) so a future managed runtime can launch with `-n` and a fixed private configuration. Include upstream requirements mbstring/posix/tokenizer/phar plus locked dependency requirements filter/json/openssl/ctype/iconv/date; verify whether any additional extensions are used by desired LSP features. Illustrative flags:
   ```sh
   PKG_CONFIG_PATH="$DEPS/lib/pkgconfig" ./configure --prefix=/rustcode-runtime \
     --disable-all --enable-cli --disable-cgi --disable-phpdbg --without-pear \
     --enable-mbstring --enable-posix --enable-tokenizer --enable-phar \
     --enable-filter --enable-ctype --with-iconv --with-openssl --with-zlib
   make -j2
   make install DESTDIR="$STAGE"
   ```
   Ensure Oniguruma is linked from its pinned dependency tree for mbstring regex; ensure no inherited PHP configuration or loader override can supply an extension from a workspace. PHP 8.4's date/json are intrinsic; confirm loaded extensions in the actual compiled executable. Full code indexing/formatting may require additional vetted options (e.g. libxml/DOM for project tooling); add them only with a source lock and regression. Native Windows PHP 8.4.29 NTS x64 ZIP (33.73 MB, SHA-256 `ed349675f2a8d34dd19867285465ee594e24157c4969c1fe7538366892f0eaa6`) is intentionally not used: [Windows has no POSIX extension](https://www.php.net/posix) and [Phpactor's exact launcher](https://github.com/phpactor/phpactor/blob/2026.11.22.0/bin/phpactor) requires it.
5. Stage each runtime as a regular-file tree, remove build logs/debug/compiler payload, keep all required native runtime files/stdlib and notices. Materialize necessary safe symlinks as verified regular files; reject traversal, aliases, hardlinks/reparse points and unexpected entries in the final archive. Use deterministic archive path sorting, fixed source epoch and normalized metadata. Measure actual compressed/expanded byte counts and SHA-256 for archive and every extracted member. Build final inputs twice and compare checksums or precisely document remaining reproducibility differences before publishing.

## Companion manifest and promotion gate

The final app-side offer must use an immutable allowlisted asset manifest built and reviewed by release tooling. Example schema (placeholders intentionally non-installable):

```json
{
  "schema": 1,
  "id": "ruby-runtime-3.4.13-linux-x86_64",
  "target": "linux-x86_64-gnu",
  "min_os": "glibc-2.39",
  "runtime_entry": "bin/ruby",
  "source_version": "ruby-3.4.13",
  "asset": {"url": "RELEASE_ASSET_NOT_YET_PUBLISHED", "bytes": null, "sha256": null},
  "files": [{"relative": "bin/ruby", "bytes": null, "sha256": null, "executable": true}],
  "lock_sbom_notices": "MANIFEST_NOT_YET_GENERATED"
}
```

Only generated, validated exact pins may enter the application's compiled provider registry. The future companion should share the existing app-private staging lease and exact-tree verification; install the runtime before the dependent server's lease, then revalidate both at launch. No global PATH mutation, shell wrapper, installation of RubyGems/Composer/project dependencies, or use of ambient loader injection. For managed Ruby, use the pinned private frozen LSP bundle, interpreter's own trusted default gem directory and absolute interpreter/server paths; keep project-global bundle behavior optional/trusted separately. For PHP use absolute verified CLI and PHAR paths and the managed private PHP config.

Before marking a target self-contained:

- Extract to at least two unrelated private directories, one with spaces and non-ASCII names. Run without `RUBYLIB`, `LD_LIBRARY_PATH`, `DYLD_*`, `PHPRC`, PHP scan overrides, home/profile changes to global configuration, system Ruby/PHP/Composer or build tools. Check Ruby `Gem.default_dir`, native Prism/RBS initialization and `$LOAD_PATH`; inspect ELF/Mach-O/PE dependency metadata for embedded build prefixes, foreign libraries and architecture/minimum OS mismatches. Check Windows UCRT on clean Windows 10/11, Linux Ubuntu 24.04/Debian 13, and macOS 14 Intel and ARM. Keep existing macOS ad-hoc signing/Gatekeeper policy; do not require disabling Gatekeeper.
- Actual LSP protocol on each target: initialize, completion, definition, document/workspace symbols, shutdown/exit and no orphan processes. Ruby test a workspace Gemfile sentinel to prove no implicit project bundle execution or package installation; verify private bundle tree stays byte-identical. PHP verify required extensions, real PHAR completion and resolve, clean stdout protocol. Confirm LSP is started only for a trusted workspace.
- Test interrupted download, digest mismatch, modified installed member, invalid runtime, incomplete dependency tree, permission denial and linked/symlink/reparse storage. No partially-ready directory or silent external fallback. Record actual download size and startup memory/time, not inferred numbers.
- Publish only verified per-target companion assets with per-file hashes, source/dependency lock and notices. Keep unsupported Windows PHPActor and any missing/incompatible-runtime status visible; do not change that row to ready because the PHAR alone was downloaded.

## Validation performed for the server-only provider

Ruby's pinned frozen Gemfile/Gemfile.lock and 486 file tree were validated with a disposable test fixture. The CI Ruby required explicit **test-only** library search paths (it is not a product runtime). Real Ruby LSP reported 0.26.11, initialized, returned a Greeter class and hello method from documentSymbol, shut down normally, left the private bundle bytes unchanged, and did not execute the workspace Gemfile sentinel or create a project bundle. Phpactor's pinned PHAR was tested with a previously prepared isolated PHP 8.3 runtime: real initialize, three completion/resolve cases, and normal shutdown; no runtime installed globally.

The Linux review VM did not have native Ruby/PHP on normal PATH. It also lacked OpenSSL, LibYAML, Oniguruma and libxml2 development headers; building full interpreters there would require substantial extra source/dependency work. No system package installation or large local compile was performed. These build recipes remain proposed release-builder work, not released companion binaries.
