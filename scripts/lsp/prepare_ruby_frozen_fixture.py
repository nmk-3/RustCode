#!/usr/bin/env python3
"""Reconstruct exact app-private Ruby LSP test fixture on Ubuntu CI.

Pure gem files only, verified source archives and fixed app-owned Gemfile/
Gemfile.lock/specs. No Ruby/gem executable, workspace code or package install.
"""
import argparse
import hashlib
from pathlib import Path
import shutil
import zipfile
from smoke_ruby_windows_lsp import prepare, PACK, FIXTURE_SHA

BUNDLE_SHA="ad7cea557f9761718892ddf79c9e5a53c07380adedad2d879ec7b230e2a1fda9"

def main():
    p=argparse.ArgumentParser()
    p.add_argument("out",type=Path)
    p.add_argument("--review-cache",type=Path)
    a=p.parse_args()
    a.out=a.out.resolve();a.out.mkdir(mode=0o700,exist_ok=False)
    work=a.out/"work";work.mkdir(mode=0o700)
    gems,pins=prepare(work,a.review_cache)
    out=a.out/"frozen-bundle.zip"
    with zipfile.ZipFile(out,"x",compression=zipfile.ZIP_DEFLATED,compresslevel=6) as z:
        for f in sorted(gems.rglob("*")):
            if f.is_symlink():raise ValueError("unexpected gem symlink")
            if not f.is_file():continue
            name=f.relative_to(gems).as_posix();data=f.read_bytes()
            assert hashlib.sha256(data).hexdigest()==pins[name]
            i=zipfile.ZipInfo(name,date_time=(1980,1,1,0,0,0));i.compress_type=zipfile.ZIP_DEFLATED;i.create_system=3;i.external_attr=0o100600<<16
            z.writestr(i,data,compress_type=zipfile.ZIP_DEFLATED,compresslevel=6)
    assert out.stat().st_size==472613 and hashlib.sha256(out.read_bytes()).hexdigest()==BUNDLE_SHA
    manifest=PACK/"ruby-lsp-frozen-fixture.json"
    assert manifest.stat().st_size==113435 and hashlib.sha256(manifest.read_bytes()).hexdigest()==FIXTURE_SHA
    shutil.copyfile(manifest,a.out/"frozen-bundle.json")
    print("Exact frozen Ruby LSP fixture from pinned upstream gems verified")
if __name__=="__main__":main()
