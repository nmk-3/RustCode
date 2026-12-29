# RustCode-managed Node language servers

Static pins for Node.js 24.24.0 (the 2026-12-09 LTS security release) and the four
language-server package groups. This is **not** the user's package manager.
Only these exact archives are downloaded; no npm commands/registry resolution,
lifecycle scripts, global installation, PATH edits, or arbitrary extraction
happen at install time. The four asset lists and per-file manifests are
compiled into the RustCode binary; they contain no third-party executable code.

## Provenance

Node official release and PGP-signed SHA-256 listing:
https://nodejs.org/en/blog/release/v24.24.0
Only the runtime executable and the official distribution LICENSE are
extracted from each exact platform archive; npm/Corepack are intentionally not
installed. The runtime supports the RustCode platforms Windows x64, GNU/Linux
x64, Mac Intel and ARM64; Node minimum OS requirements are Windows 10,
GNU/Linux glibc 2.28/kernel 4.18, macOS 13.5 (RustCode supports macOS 14+).

The group `*.package.json` and `*.package-lock.json` files record exact direct
dependencies and npm lockfile-v3 closure generated against the public npm
registry, with dev and optional dependencies omitted. Every installed npm
archive was checked against the lockfile SHA-512 SRI and its SHA-256
independently computed from those verified bytes. Optional Pyright fsevents is
omitted: Pyright can operate with its cross-platform file-watch fallback; use
native macOS tests before claiming full functionality there.

The official npm release of Pyright is 1.1.414 (1.1.415 had a source tag but no
public npm artifact at the audit date). TypeScript Language Server 6.1.0 is
paired with TypeScript 6.0.3; independent package trees keep the extracted VS
Code servers' TypeScript 4.x dependencies separate. Bash 5.8.1 and VS Code
servers 4.10.0 retain the upstream server code and use explicit dependency
overrides in their group package manifests to remove known vulnerable
transitive versions. All four exact graphs returned zero findings from npm
audit at lock generation (2026-12-29). That is a registry snapshot, not proof
of absence of vulnerabilities. Keep the installed server versions and
dependency lock graph synchronized and rerun advisories and protocol smoke
tests on every lock update.

Every included npm package preserves its bundled LICENSE/NOTICE files. Two
npm tarballs omitted a license file; exact upstream MIT license text is
included separately and installed with a compiled SHA-256 pin:

* bash-language-server: https://github.com/bash-lsp/bash-language-server/blob/server-5.8.1/LICENSE
  (license blob 8cb935308fda0209ec5a8bd7fbff4cb0965bae7d)
* @vscode/l10n: https://github.com/microsoft/vscode-l10n/blob/95f82a6bbb54e7b60545368728edd4cd6f98ba6e/LICENSE
  (license blob 9e841e7a26e4eb057b24511e7b92d42b257a80e5)

## Manifest data format

Each assets TSV row is `name, URL, exact byte count, SHA-256, codec`.
Each files TSV row is `asset-index, installation-relative path, exact file
byte count, SHA-256, executable (0/1), offset, packed length, stored (0/1)`.
The delimiter is ASCII tab and records use LF. TAR+GZip offsets are absolute
offsets within the uncompressed TAR byte stream. ZIP offsets refer to exact
compressed/stored file data, not local headers. No runtime archive paths,
symlinks, member headers or file mode claims are read or trusted. The
read-only pin verifier checks the exact completed file tree.

Package trees remain separate from the private shared Node runtime. A new
dependency lock requires a new versioned installation key; the app must
never overwrite a different existing tree.
