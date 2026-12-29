#!/usr/bin/env python3
"""Build reviewed Ruby Linux runtime + exact corresponding source archive.

No system runtime install, no package-maintainer scripts, no source execution.
All inputs are pinned. The release workflow verifies fixed final archive bytes.
"""
import argparse
import hashlib
import json
import shutil
import subprocess
import sys
from pathlib import Path
from urllib.parse import urlparse
from urllib.request import build_opener, HTTPRedirectHandler, Request
import zipfile

ROOT=Path(__file__).resolve().parents[2]
PACK=ROOT/"packaging/lsp"
RUBY_BUILDER={"name":"ruby-3.4.13-ubuntu-24.04-x64.tar.gz","url":"https://github.com/ruby/ruby-builder/releases/download/ruby-3.4.13/ruby-3.4.13-ubuntu-24.04-x64.tar.gz","bytes":41688814,"sha256":"8e750fa27c5a8c6522a29e77b09f51dbde1853871d6e79d7f9b92419f1c6924b"}
RUBY_SOURCE={"name":"ruby-3.4.13.tar.xz","url":"https://cache.ruby-lang.org/pub/ruby/3.4/ruby-3.4.13.tar.xz","bytes":16860020,"sha256":"6474dff9c02ea685fc44877a4807a27366bf109b176dad182108bb8c96d09589"}
BUILDER_SOURCE={"name":"ruby-builder-288510b753737ed979e92602f29cb7ce49e7f863.tar.gz","url":"https://codeload.github.com/ruby/ruby-builder/tar.gz/288510b753737ed979e92602f29cb7ce49e7f863","bytes":8092,"sha256":"f9b7da17621eaf30b2ac9e248848a3fb2788462d0e688895eddcff8b6f5d684f"}
HOSTS={"github.com","release-assets.githubusercontent.com","objects.githubusercontent.com","cache.ruby-lang.org","codeload.github.com","archive.ubuntu.com"}

def hash_file(p):
    h=hashlib.sha256()
    with p.open("rb") as f:
        for b in iter(lambda:f.read(1<<20),b""):h.update(b)
    return h.hexdigest()

def permitted_url(url):
    p=urlparse(url)
    return p.scheme=="https" and p.hostname in HOSTS and not p.username and not p.password and p.port in (None,443)

class StrictRedirect(HTTPRedirectHandler):
    def redirect_request(self,req,fp,code,msg,headers,newurl):
        if not permitted_url(newurl):
            raise ValueError(f"Unapproved redirect host {urlparse(newurl).hostname}")
        return super().redirect_request(req,fp,code,msg,headers,newurl)

def get(pin,dest,cache=None):
    dest.parent.mkdir(parents=True,exist_ok=True)
    if not permitted_url(pin["url"]):
        raise ValueError("Invalid pinned URL")
    if cache is not None and cache.is_file() and not cache.is_symlink():
        if cache.stat().st_size!=pin["bytes"] or hash_file(cache)!=pin["sha256"]:
            raise ValueError("Invalid cached input")
        with dest.open("xb") as f,cache.open("rb") as r:shutil.copyfileobj(r,f)
    else:
        with build_opener(StrictRedirect()).open(Request(pin["url"],headers={"User-Agent":"RustCode-reviewed-Ruby-companion"}),timeout=60) as r, dest.open("xb") as f:
            total=0
            while b:=r.read(1<<20):
                total+=len(b)
                if total>pin["bytes"]:raise ValueError("Input exceeds exact size")
                f.write(b)
    if dest.stat().st_size!=pin["bytes"] or hash_file(dest)!=pin["sha256"]:
        raise ValueError(f"Input hash/size mismatch: {dest.name}")

def stored_zip(output,files):
    with zipfile.ZipFile(output,"x",compression=zipfile.ZIP_STORED) as z:
        for name,src in sorted(files.items()):
            i=zipfile.ZipInfo(name,date_time=(1980,1,1,0,0,0));i.create_system=3;i.external_attr=0o100644<<16
            with src.open("rb") as r,z.open(i,"w") as w:shutil.copyfileobj(r,w)
    with zipfile.ZipFile(output) as z:
        if z.testzip() is not None or len(z.infolist())!=len(files):raise ValueError("Source bundle damaged")

def main():
    p=argparse.ArgumentParser()
    p.add_argument("out",type=Path)
    # A local, hash-checked cache is optional for reviewer reproduction only.
    p.add_argument("--review-cache",type=Path)
    a=p.parse_args()
    a.out.mkdir(mode=0o700,parents=False,exist_ok=False)
    work=a.out/"work";work.mkdir(mode=0o700)
    ruby=work/"ruby";deb=work/"debs";src=work/"sources"
    cache=a.review_cache
    for pin in (RUBY_BUILDER,RUBY_SOURCE):
        get(pin,ruby/pin["name"],cache/"ruby"/pin["name"] if cache else None)
    provenance=json.loads((PACK/"ruby-linux-ubuntu-provenance.json").read_text())
    for package,d in provenance.items():
        epoch=d["Version"].split(":",1)
        filename=Path(d["Filename"]).name
        if len(epoch)==2:
            filename=filename.replace(package+"_",package+"_"+epoch[0]+"%3a",1)
        pin={"url":"https://archive.ubuntu.com/ubuntu/"+d["Filename"],"sha256":d["SHA256"],"bytes":int(d["Size"])}
        get(pin,deb/filename,cache/"debs"/filename if cache else None)
    exact_sources=json.loads((PACK/"ruby-linux-corresponding-sources.json").read_text())
    if {d["Source"] for d in provenance.values()}!=set(exact_sources):
        raise ValueError("Missing corresponding source package")
    for package,row in exact_sources.items():
        binary=next(d for d in provenance.values() if d["Source"]==package)
        if binary["Version"]!=row["version"]:raise ValueError("Corresponding source version mismatch")
        for pin in row["files"]:
            get(pin,src/package/pin["name"],cache/"ruby"/"corresponding-src"/package/pin["name"] if cache else None)
    get(BUILDER_SOURCE,src/BUILDER_SOURCE["name"],cache/"ruby"/"corresponding-src"/BUILDER_SOURCE["name"] if cache else None)
    subprocess.run([sys.executable,str(PACK/"pack-ruby-linux.py"),"--ruby-inputs",str(ruby),"--deb-inputs",str(deb),"--out",str(work/"packed")],check=True)
    packed=work/"packed"
    companion=packed/"RustCode-Ruby-3.4.13-linux-x86_64.tar.gz"
    shutil.copyfile(companion,a.out/companion.name)
    # Ship the actual matching Ruby and native library source inputs, Debian
    # patch/build instructions, exact Ruby-builder source, and notices together.
    bundle={f"source/{x.relative_to(src).as_posix()}":x for x in src.rglob("*") if x.is_file()}
    bundle["source/"+RUBY_SOURCE["name"]]=ruby/RUBY_SOURCE["name"]
    bundle.update({"notices/"+x.relative_to(packed/"runtime/notices").as_posix():x for x in (packed/"runtime/notices").rglob("*") if x.is_file()})
    for name in ("pack-ruby-linux.py","ruby-linux-ubuntu-provenance.json","ruby-linux-corresponding-sources.json"):
        bundle["build/"+name]=PACK/name
    bundle["build/"+Path(__file__).name]=Path(__file__)
    stored_zip(a.out/"RustCode-Ruby-3.4.13-linux-x86_64-source.zip",bundle)
    shutil.copyfile(packed/"manifest.json",a.out/"ruby-runtime-manifest.json")
    for f in (a.out/companion.name,a.out/"RustCode-Ruby-3.4.13-linux-x86_64-source.zip"):
        print(f.name,f.stat().st_size,hash_file(f))
if __name__=="__main__":main()
