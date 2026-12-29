#!/usr/bin/env python3
"""Verify pre-built release companion assets against reviewed immutable pins."""
import argparse
import hashlib
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
PINS = ROOT / "editor/src/lsp/go_pins/companion-release.tsv"
TARGETS = {"linux-x86_64", "windows-x86_64", "macos-x86_64", "macos-aarch64"}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--tag", help="require matching new stable RustCode tag")
    parser.add_argument("--write-sidecars", action="store_true")
    opts = parser.parse_args()
    if opts.tag:
        versions = re.findall(r'^version = "(\d+\.\d+\.\d+)"$', (ROOT / "editor/Cargo.toml").read_text(), re.M)
        if len(versions) != 1 or opts.tag != "v" + versions[0] or tuple(map(int, versions[0].split("."))) <= (1, 0, 1):
            raise SystemExit("Companion release requires exact new stable Cargo tag (>v1.0.1)")
    seen_targets, names = set(), set()
    for line in PINS.read_text(encoding="utf-8").splitlines():
        target, name, size, expected = line.split("\t")
        if target not in TARGETS or target in seen_targets or name in names or not re.fullmatch(r"[0-9a-f]{64}", expected):
            raise SystemExit("Invalid reviewed companion pins")
        if name != f"RustCode-gopls-v0.24.0-go1.27.5-{target}.zip":
            raise SystemExit("Unexpected companion name")
        seen_targets.add(target)
        names.add(name)
        f = opts.directory / name
        if not f.is_file() or f.is_symlink() or f.stat().st_size != int(size):
            raise SystemExit(f"Missing or mismatched companion: {name}")
        with f.open("rb") as input_file:
            actual = hashlib.file_digest(input_file, "sha256").hexdigest()
        if actual != expected:
            raise SystemExit(f"Companion SHA mismatch: {name}")
        sidecar = f.with_name(f.name + ".sha256")
        text = f"{expected}  {name}\n"
        if opts.write_sidecars and not sidecar.exists():
            with sidecar.open("x", encoding="ascii", newline="\n") as handle:
                handle.write(text)
        if not sidecar.is_file() or sidecar.is_symlink() or sidecar.read_bytes() != text.encode("ascii"):
            raise SystemExit(f"Invalid companion sidecar: {name}")
        print(f"Verified {name}")
    if seen_targets != TARGETS or {f.name for f in opts.directory.glob("*.zip")} != names:
        raise SystemExit("Missing or unexpected companion artifacts")


if __name__ == "__main__":
    main()
