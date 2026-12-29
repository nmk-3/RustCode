#!/usr/bin/env python3
"""Fail closed unless BOTH reviewed Ruby runtime and corresponding source exist."""
import argparse
import hashlib
from pathlib import Path
import re

ROOT=Path(__file__).resolve().parents[2]
PINS=(
    ("RustCode-Ruby-3.4.13-linux-x86_64.tar.gz",41557666,"e6369ce0913e27ef42196adb3d5e2505ad1a2b4bf34d2af9643f6be11d75d6db"),
    ("RustCode-Ruby-3.4.13-linux-x86_64-source.zip",36729932,"63f448df6e4ef5bbb3b698d92a750888489e706059b1a8d7dd28200b8cff0f02"),
)

def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("directory",type=Path)
    p.add_argument("--tag")
    p.add_argument("--write-sidecars",action="store_true")
    a=p.parse_args()
    if a.tag:
        versions=re.findall(r'^version = "(\d+\.\d+\.\d+)"$',(ROOT/"editor/Cargo.toml").read_text(),re.M)
        if len(versions)!=1 or a.tag!="v"+versions[0] or tuple(map(int,versions[0].split(".")))<=(1,0,1):
            raise SystemExit("Ruby companion requires exact future stable Cargo tag (>v1.0.1)")
    for name,size,expected in PINS:
        f=a.directory/name
        if f.is_symlink() or not f.is_file() or f.stat().st_size!=size:
            raise SystemExit(f"Missing or mismatched Ruby companion asset: {name}")
        with f.open("rb") as inp:
            if hashlib.file_digest(inp,"sha256").hexdigest()!=expected:
                raise SystemExit(f"SHA mismatch: {name}")
        sc=f.with_name(name+".sha256"); data=f"{expected}  {name}\n".encode("ascii")
        if a.write_sidecars and not sc.exists():
            with sc.open("xb") as out:out.write(data)
        if sc.is_symlink() or not sc.is_file() or sc.read_bytes()!=data:
            raise SystemExit(f"Invalid SHA sidecar: {name}")
        print(f"Verified {name}")
if __name__=="__main__":main()
