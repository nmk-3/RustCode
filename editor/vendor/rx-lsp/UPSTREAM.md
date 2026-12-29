# Bundled rx-lsp 1.0.0

Upstream: https://github.com/nmk-3/rx-lsp
Published commit: 4fc2debed1f78ba1e602c6dfdf7896c0cfc1dde2 (tree 991a99d20aa98d2540a8444c4da14d98496e0423)
Version: 1.0.0
Upstream source ZIP SHA-256: 5ab3f6f33bebc6c972bd98093d5d94b8a021336993ae823e27ed602db1cc76ea
License: MIT (see LICENSE).

The tracked source files were copied from the verified release source tree.
Only Cargo.toml (private library target, no separate binary/profile) and
src/main.rs (replace standalone argument handling with run_stdio()) were
adapted. Parser, resolver, protocol, diagnostics and workspace behavior remain
the upstream implementation. RustCode builds this crate from its existing
locked dependency graph and runs the endpoint in a child of its own executable.
The build and application do not download or install an external language server.
The source hashes describe the exact adapted build inputs and retained test
fixtures. Review an upstream update and regenerate these pins intentionally.
