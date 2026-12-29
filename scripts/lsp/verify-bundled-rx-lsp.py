"""Verify the tracked, reviewed rx-lsp build inputs without downloads."""
from hashlib import sha256
from pathlib import Path

repo = Path(__file__).resolve().parents[2]
root = repo / "editor/vendor/rx-lsp"
expected = {}
for row in (root / "SOURCE-SHA256SUMS").read_text(encoding="ascii").splitlines():
    digest, relative = row.split("  ", 1)
    parts = relative.split("/")
    if (len(digest) != 64 or any(c not in "0123456789abcdef" for c in digest)
            or any(p in ("", ".", "..") for p in parts) or "\\" in relative
            or relative in expected):
        raise SystemExit(f"Invalid bundled rx-lsp source pin: {row}")
    expected[relative] = digest

actual = {"Cargo.toml", "LICENSE", "README.md", "tests/languages.json"}
for path in (root / "src").rglob("*"):
    if path.is_symlink():
        raise SystemExit(f"Unexpected link in bundled source: {path.name}")
    if path.is_file():
        actual.add(path.relative_to(root).as_posix())
if actual != set(expected):
    raise SystemExit("Exact bundled rx-lsp source membership differs from reviewed pins")
for relative, digest in expected.items():
    path = root / relative
    if any(parent.is_symlink() for parent in [path, *path.parents] if parent.is_relative_to(root)):
        raise SystemExit(f"Unexpected link in bundled source: {relative}")
    if sha256(path.read_bytes()).hexdigest() != digest:
        raise SystemExit(f"Bundled rx-lsp source digest mismatch: {relative}")
print(f"Bundled rx-lsp 1.0.0 source pins verified ({len(expected)} files)")
