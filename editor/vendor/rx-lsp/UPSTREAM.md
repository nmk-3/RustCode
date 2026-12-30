# Bundled rx-lsp 1.0.0 (Stage31)

Upstream project: https://github.com/nmk-3/rx-lsp
Previous published-source base: 4fc2debed1f78ba1e602c6dfdf7896c0cfc1dde2
Version: 1.0.0
Reviewed local Stage31 source ZIP SHA-256: 796f22705045fc65fc9bc8848e7e3fc54a3df6c185af79963acd8a551fd0ccb2
License: MIT (see LICENSE).

This vendor update uses the verified, unpublished Stage31 candidate, not a
claim that the candidate is the previous upstream published commit. All
selected Rust source files, README, license, and language samples are copied
exactly; Cargo.toml retains the existing private library adapter and main.rs
replaces the standalone CLI with the existing run_stdio() entry point.
RustCode builds the server from its locked dependency graph and starts one
child of its own executable, without downloading or installing an external
language server. SOURCE-SHA256SUMS pins the exact adapted build inputs.
