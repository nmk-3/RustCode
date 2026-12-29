#!/usr/bin/env python3
"""Repack pinned, already downloaded Ruby and Ubuntu package bytes for review.

No network, package installation, maintainer scripts, or arbitrary extraction.
Inputs must be preserved by release CI; do not advance pins automatically.
The manifest output is a review input, never a trust source for the application.
"""
import argparse
import gzip
import hashlib
import io
import json
import os
from pathlib import Path, PurePosixPath
import subprocess
import tarfile

RUBY = ("ruby-3.4.13-ubuntu-24.04-x64.tar.gz", "8e750fa27c5a8c6522a29e77b09f51dbde1853871d6e79d7f9b92419f1c6924b")
SOURCE = ("ruby-3.4.13.tar.xz", "6474dff9c02ea685fc44877a4807a27366bf109b176dad182108bb8c96d09589")
# SHA-256 values from the signed Ubuntu Noble/Noble-updates amd64 package index.
# Retain source packages and license obligations before redistribution.
DEBS = (
    ("libgmp10_2%3a6.3.0+dfsg-2ubuntu6.1_amd64.deb", "285f8a505dfa8e1b33f357a9d8d3477ad35bf18c0b34771a6df4c25923f3ae0d", "libgmp10", {"libgmp.so.10.5.0":"libgmp.so.10"}),
    ("libcrypt1_1%3a4.4.36-4build1_amd64.deb", "9474785cd6f398512bf8c305c3901dbb111569dccb6f5832002373c0a8ac5832", "libcrypt1", {"libcrypt.so.1.1.0":"libcrypt.so.1"}),
    ("libyaml-0-2_0.2.5-1build1_amd64.deb", "f5271b120d936dcc7ddf17b9e718df41d55386a6075555d0c634925eaef0b2ac", "libyaml-0-2", {"libyaml-0.so.2.0.9":"libyaml-0.so.2"}),
    ("libffi8_3.4.6-1build1_amd64.deb", "637e6a7744de08cd331a41f4efd0d24e6ea9064843dea9d1c6ca87bdb5f038a2", "libffi8", {"libffi.so.8.1.4":"libffi.so.8"}),
    ("libssl3t64_3.0.13-0ubuntu3.18_amd64.deb", "c2c941886904b537c1ce781eb0f6a4ff212c57daa699a1c721863693422049b9", "libssl3t64", {"libcrypto.so.3":"libcrypto.so.3","libssl.so.3":"libssl.so.3"}),
    ("zlib1g_1%3a1.3.dfsg-3.1ubuntu2.3_amd64.deb", "376249c8de139568221dbb242318cc8cb8f02299e3a62b7432948e1754fbddf9", "zlib1g", {"libz.so.1.3":"libz.so.1"}),
)
MAX_FILE = 30 * 1024 * 1024
MAX_TOTAL = 160 * 1024 * 1024

def sha(data):
    return hashlib.sha256(data).hexdigest()

def verified(path, expected):
    if path.is_symlink() or not path.is_file() or sha(path.read_bytes()) != expected:
        raise ValueError(f"Unverified input {path}")
    return path

def safe_name(name):
    p = PurePosixPath(name)
    if p.is_absolute() or any(x in ("", ".", "..") for x in p.parts) or "\\" in name or ":" in name or not p.parts:
        raise ValueError(name)
    return p.as_posix()

def main():
    p=argparse.ArgumentParser()
    p.add_argument("--ruby-inputs", required=True, type=Path)
    p.add_argument("--deb-inputs", required=True, type=Path)
    p.add_argument("--out", required=True, type=Path)
    args=p.parse_args()
    args.out.mkdir(mode=0o700, parents=False, exist_ok=False)
    tree=args.out/"runtime"
    tree.mkdir(mode=0o700)
    files = {}
    total=0

    def add(name, data, executable=False):
        nonlocal total
        name=safe_name(name)
        if name.casefold() in files or not 0 <= len(data) <= MAX_FILE:
            raise ValueError(f"duplicate or oversized {name}")
        total+=len(data)
        if total>MAX_TOTAL:
            raise ValueError("runtime exceeds size cap")
        dest=tree/name
        dest.parent.mkdir(mode=0o700,parents=True,exist_ok=True)
        with dest.open("xb") as out: out.write(data)
        os.chmod(dest,0o700 if executable else 0o600)
        files[name.casefold()] = (name, len(data), sha(data), executable)

    with tarfile.open(verified(args.ruby_inputs/RUBY[0],RUBY[1])) as t:
        for m in t:
            if not m.isfile():
                continue
            name=m.name
            if name=="x64/bin/ruby":
                dest="bin/ruby"
            elif name=="x64/lib/libruby.so.3.4.13":
                # Materialize the SONAME as a regular, SHA-pinned file, no links.
                dest="lib/libruby.so.3.4"
            elif name.startswith("x64/lib/ruby/") and not any(s in name for s in ("/gems/3.4.0/doc/","/gems/3.4.0/cache/","/gems/3.4.0/plugins/")):
                dest=name.removeprefix("x64/")
            else:
                continue
            if m.size>MAX_FILE: raise ValueError(name)
            add(dest,t.extractfile(m).read(),dest=="bin/ruby")
    with tarfile.open(verified(args.ruby_inputs/SOURCE[0],SOURCE[1])) as t:
        for name in ("BSDL","COPYING","COPYING.ja","GPL","LEGAL"):
            data=t.extractfile("ruby-3.4.13/"+name).read()
            add("notices/ruby/"+name,data)

    for filename, digest, package, mapping in DEBS:
        raw=subprocess.check_output(["dpkg-deb","--fsys-tarfile",str(verified(args.deb_inputs/filename,digest))])
        if len(raw)>MAX_FILE: raise ValueError(package)
        with tarfile.open(fileobj=io.BytesIO(raw)) as t:
            for src,dst in mapping.items():
                m=t.getmember("./usr/lib/x86_64-linux-gnu/"+src)
                if not m.isfile() or m.size>MAX_FILE: raise ValueError(src)
                add("lib/"+dst,t.extractfile(m).read())
            notice=t.getmember("./usr/share/doc/"+package+"/copyright")
            if not notice.isfile(): raise ValueError(package+" notice")
            add("notices/ubuntu/"+package+".copyright",t.extractfile(notice).read())

    entries=sorted(files.values())
    archive=args.out/"RustCode-Ruby-3.4.13-linux-x86_64.tar.gz"
    offset=0
    manifest=[]
    with archive.open("xb") as raw,gzip.GzipFile(filename="", fileobj=raw,mode="wb",mtime=0,compresslevel=6) as gz:
        with tarfile.open(fileobj=gz,mode="w|",format=tarfile.USTAR_FORMAT) as t:
            for name,n,digest,exe in entries:
                info=tarfile.TarInfo(name);info.size=n;info.mode=0o700 if exe else 0o600;info.mtime=0
                # USTAR name splitting adds no extra header. Reject unrepresentable names.
                info.tobuf(format=tarfile.USTAR_FORMAT)
                with (tree/name).open("rb") as src: t.addfile(info,src)
                manifest.append(dict(relative=name,bytes=n,sha256=digest,executable=exe,offset=offset+512,packed_bytes=n,deflate=False))
                offset+=512+((n+511)//512)*512
    # Independent archive replay: verify regular members and offset consistency.
    with tarfile.open(archive) as t:
        actual=t.getmembers()
        assert len(actual)==len(manifest)
        for a,e in zip(actual,manifest):
            assert a.isfile() and a.name==e["relative"] and a.offset_data==e["offset"] and sha(t.extractfile(a).read())==e["sha256"]
    result=dict(schema=1, target="linux-x86_64", ruby="3.4.13", archive=archive.name,bytes=archive.stat().st_size,sha256=sha(archive.read_bytes()), expanded_file_bytes=total,files=manifest,
        provenance={"ruby_builder":RUBY,"ruby_source":SOURCE,"ubuntu_debs":[d[:3] for d in DEBS]}, release_status="unpublished-review-candidate")
    (args.out/"manifest.json").write_text(json.dumps(result,indent=2)+"\n")
    print(json.dumps({k:v for k,v in result.items() if k!="files"},indent=2))
    print("files",len(manifest))
if __name__=="__main__":
    main()
