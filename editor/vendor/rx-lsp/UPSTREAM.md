# Bundled rx-lsp 1.0.0 (reviewed Stage20 R2)

Upstream project: https://github.com/nmk-3/rx-lsp
Published-source base: eac2e6bba56daa20eb0505ea2ae6a3d7866b511b
Version: 1.0.0
Reviewed local Stage20 R2 source ZIP SHA-256: 794077eb63d3e67d717e9ebea8ff33d2398a7a74bf6e274d6fbe25fe862afb2f
License: MIT (see LICENSE).

This vendor update uses the verified, unpublished Stage20 R2 candidate, not a
claim that the candidate is an upstream published commit. All selected Rust
source files, README, license and language samples are copied exactly.
Cargo.toml retains the existing private library adapter, and only the
standalone CLI tail in main.rs is replaced with the existing run_stdio()
entry point. Standalone tests, build outputs and packaging are not imported.
SOURCE-SHA256SUMS pins the exact adapted build inputs. R2 retains the same
Stage20 behavior with an equivalent predicate accepted by Rust 1.94 Clippy.

RustCode builds the server from its locked dependency graph and normally
starts one child of its own executable, without downloading or installing
an external language server. Users may explicitly approve an optional
external server in global Settings; the bundled default remains rx-lsp.
Server-side language capabilities are not a claim that RustCode exposes
every protocol operation through its editor UI.

## Local RustCode review candidate (2027-01-01)

This isolated RustCode-only follow-up tightens rename edit proof for ordinary
Python and JavaScript/TypeScript binding writes, Python identifiers, labels
and special methods, and PHP case-insensitive function/type spelling, with
conservative language-specific name restrictions and regression tests. It is
a local candidate, not an upstream published commit or a claim that the
standalone repository is synchronized. Unproven covered cases decline edits;
read-only navigation is unchanged. This is not full dynamic-language or
compiler-backed semantic equivalence.

## Local regex diagnostics candidate (2027-01-01)

This isolated RustCode-only follow-up corrects dialect-specific scalar
ordering for control/bell escapes, treats unresolved named Unicode
characters conservatively, handles Java quoted literal sequences in classes,
and bounds Python call-literal lookahead across comments and blank lines
with corresponding incremental scanner rewind. It is not an upstream
published commit or synchronized standalone release.
