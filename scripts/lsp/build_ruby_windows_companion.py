#!/usr/bin/env python3
"""Repack exact RubyInstaller runtime and matching signed MSYS2 sources.

Release preparation only: never install packages or execute upstream build
scripts, nor release an artifact until native smoke + paired source gate pass.
"""
import argparse
import ctypes as c
import ctypes.util
import hashlib
import io
import json
from pathlib import Path
import shutil
import stat
import subprocess
import sys
import tarfile
import zipfile
from build_ruby_companion import get, stored_zip, HOSTS, ROOT, PACK, RUBY_SOURCE

HOSTS.update({"repo.msys2.org","raw.githubusercontent.com"})
INSTALLER={"name":"rubyinstaller-3.4.13-1-x64.7z","url":"https://github.com/oneclick/rubyinstaller2/releases/download/RubyInstaller-3.4.13-1/rubyinstaller-3.4.13-1-x64.7z","bytes":16051693,"sha256":"228d698c2311dee6207017634faac64a07b7208cdc7a6a50972c4b19d9153a42"}
RUNTIME="RustCode-Ruby-3.4.13-windows-x86_64.zip"
RUNTIME_SHA="2b1bd11b0dcab44ac0cbd06d14bc573e6c30d6151b319b03cad3e5126c731d49"

def sha(data):return hashlib.sha256(data).hexdigest()

def read_selected(path, wanted):
    """Read selected regular entries in the already verified MSYS2 tar.zst."""
    a=c.CDLL(ctypes.util.find_library("archive") or "libarchive.so.13")
    P=c.c_void_p;C=c.c_char_p;I=c.c_int;Q=c.c_int64
    for n,r,x in [
      ("archive_read_new",P,[]),("archive_read_support_format_tar",I,[P]),("archive_read_support_filter_all",I,[P]),
      ("archive_read_open_filename",I,[P,C,c.c_size_t]),("archive_read_next_header",I,[P,c.POINTER(P)]),
      ("archive_entry_pathname",C,[P]),("archive_entry_filetype",I,[P]),("archive_entry_size",Q,[P]),
      ("archive_read_data_skip",I,[P]),("archive_read_data",c.c_ssize_t,[P,P,c.c_size_t]),("archive_read_free",I,[P])]:
        f=getattr(a,n);f.restype=r;f.argtypes=x
    h=a.archive_read_new()
    if not h:raise RuntimeError("libarchive unavailable")
    result={}
    try:
        assert a.archive_read_support_format_tar(h)==0 and a.archive_read_support_filter_all(h)==0
        assert a.archive_read_open_filename(h,str(path).encode(),65536)==0
        e=P(); count=0
        while True:
            rc=a.archive_read_next_header(h,c.byref(e))
            if rc==1:break
            if rc!=0:raise ValueError("Invalid signed archive")
            count+=1
            if count>100000:raise ValueError("Too many members")
            name=a.archive_entry_pathname(e).decode("utf-8")
            if wanted(name) and a.archive_entry_filetype(e)!=stat.S_IFDIR:
                assert a.archive_entry_filetype(e)==stat.S_IFREG and name not in result
                size=a.archive_entry_size(e); assert 0<=size<=64*1024*1024
                data=bytearray();buf=c.create_string_buffer(65536)
                while len(data)<size:
                    got=a.archive_read_data(h,buf,min(len(buf),size-len(data)))
                    if got<=0:raise ValueError("Truncated archive member")
                    data.extend(buf.raw[:got])
                assert a.archive_read_data(h,buf,1)==0
                result[name]=bytes(data)
            else:assert a.archive_read_data_skip(h)==0
    finally:a.archive_read_free(h)
    return result

def exact_key(asc,out,fingerprint,home):
    subprocess.run(["gpg","--batch","--homedir",str(home),"--dearmor","--output",str(out),str(asc)],check=True)
    buf=subprocess.check_output(["gpg","--batch","--homedir",str(home),"--show-keys","--with-colons","--with-fingerprint",str(out)],text=True)
    primary=next(line.split(":")[9] for line in buf.splitlines() if line.startswith("fpr:"))
    if primary!=fingerprint:raise ValueError("Unexpected signing authority")

def verify_sig(path,sig,key,fingerprint):
    result=subprocess.run(["gpgv","--status-fd","1","--keyring",str(key),str(sig),str(path)],capture_output=True,text=True,check=True)
    matches=[x.split()[2] for x in result.stdout.splitlines() if x.startswith("[GNUPG:] VALIDSIG ")]
    if matches!=[fingerprint]:raise ValueError("Invalid signing fingerprint")
    print("Verified signature",path.name,fingerprint)

def add_bytes(bundle,work,name,data):
    p=work/"bundle-inputs"/name
    p.parent.mkdir(parents=True,exist_ok=True)
    with p.open("xb") as f:f.write(data)
    bundle[name]=p

def main():
    p=argparse.ArgumentParser();p.add_argument("out",type=Path);p.add_argument("--review-cache",type=Path);a=p.parse_args()
    a.out=a.out.resolve();a.out.mkdir(mode=0o700,exist_ok=False);work=a.out/"work";work.mkdir(mode=0o700)
    cache=a.review_cache; cache=cache.resolve() if cache else None
    meta=json.loads((PACK/"ruby-windows-msys2-provenance.json").read_text());bundle={}
    installer=work/INSTALLER["name"];ruby=work/RUBY_SOURCE["name"]
    for pin,out in ((INSTALLER,installer),(RUBY_SOURCE,ruby)):
        get(pin,out,cache/pin["name"] if cache else None)
    subprocess.run([sys.executable,str(PACK/"pack-ruby-windows-review.py"),"--input",str(installer),"--ruby-source",str(ruby),"--out",str(work/"packed")],check=True)
    packed=work/"packed"
    artifact=packed/"RustCode-Ruby-3.4.13-windows-x86_64-review.zip"
    assert sha(artifact.read_bytes())==RUNTIME_SHA and artifact.stat().st_size==13990976
    shutil.copyfile(artifact,a.out/RUNTIME)
    shutil.copyfile(packed/"manifest.json",a.out/"manifest.json")
    bundle["source/"+ruby.name]=ruby

    # MSYS2 signed package/source pairs and exact release key. Every copied
    # third-party DLL must match a signed binary member and its source base.
    key_asc=work/"lazka.asc";get(meta["key"],key_asc,cache/"msys2-review/keyring/packager/lazka.asc" if cache else None)
    gh=work/"gnupg";gh.mkdir(mode=0o700)
    key=work/"lazka.gpg";exact_key(key_asc,key,meta["signer"],gh)
    bundle["signing/lazka.asc"]=key_asc
    matched=set(); sources=set();binary_bases=set()
    with zipfile.ZipFile(artifact) as runtime:
        dlls={i.filename for i in runtime.infolist() if i.filename.endswith(".dll") and not i.filename.endswith("x64-ucrt-ruby340.dll")}
        if dlls!=set(meta["matches"]):raise ValueError("Incomplete non-Ruby DLL inventory")
        for row in meta["msys2"]:
            kind=row["kind"];pin=row["package"];sigpin=row["signature"]
            payload=work/kind/pin["name"];sig=work/kind/sigpin["name"]
            for q,d in ((pin,payload),(sigpin,sig)):
                get(q,d,cache/"msys2-review"/kind/q["name"] if cache else None)
            verify_sig(payload,sig,key,meta["signer"])
            bundle[f"signatures/{kind}/{sig.name}"]=sig
            if kind=="binary":
                expected={k:(m,d) for k,(n,m,d) in meta["matches"].items() if n==pin["name"]}
                selected=read_selected(payload,lambda n:n in (".PKGINFO",".BUILDINFO") or "/share/licenses/" in n or n in {x[0] for x in expected.values()})
                info=selected[".PKGINFO"].decode();pkgbase=next(x.split(" = ",1)[1] for x in info.splitlines() if x.startswith("pkgbase = "))
                pkgver=next(x.split(" = ",1)[1] for x in info.splitlines() if x.startswith("pkgver = "))
                binary_bases.add((pkgbase,pkgver))
                for name,(member,digest) in expected.items():
                    assert sha(selected[member])==digest and sha(runtime.read(name))==digest
                    matched.add(name)
                for member,data in selected.items():
                    if member in (".PKGINFO",".BUILDINFO") or "/share/licenses/" in member:
                        add_bytes(bundle,work,f"notices/msys2/{pin['name']}/{member.replace('/','__').lstrip('.')}",data)
            else:
                selected=read_selected(payload,lambda n:n.endswith("/PKGBUILD") or n.endswith("/.SRCINFO") or n.endswith("/gmp-6.3.0.tar.xz") or n.endswith("/libyaml-0.2.5.tar.gz"))
                info=next(b.decode() for n,b in selected.items() if n.endswith("/.SRCINFO"))
                base=next(x.split(" = ",1)[1] for x in info.splitlines() if x.strip().startswith("pkgbase = "))
                pkgver=next(x.split(" = ",1)[1] for x in info.splitlines() if x.strip().startswith("pkgver = "))
                pkgrel=next(x.split(" = ",1)[1] for x in info.splitlines() if x.strip().startswith("pkgrel = "))
                sources.add((base,pkgver+"-"+pkgrel))
                bundle[f"source/msys2/{payload.name}"]=payload
                for n,b in selected.items():
                    if n.endswith(("/PKGBUILD","/.SRCINFO")):
                        add_bytes(bundle,work,f"build/msys2/{payload.name}/{Path(n).name.lstrip('.')}",b)
                    elif n.endswith(("/gmp-6.3.0.tar.xz","/libyaml-0.2.5.tar.gz")):
                        with tarfile.open(fileobj=io.BytesIO(b)) as t:
                            for m in t.getmembers():
                                if m.isfile() and len(m.name.split("/"))==2 and Path(m.name).name.lower().startswith(("copying","license","copyright")):
                                    add_bytes(bundle,work,f"notices/msys2/{payload.name}/{Path(m.name).name}",t.extractfile(m).read())
    if matched!=dlls or binary_bases!=sources:
        raise ValueError(f"Missing matching DLL/source: {dlls-matched}, {binary_bases-sources}")

    # MRI source and the exact RubyInstaller release and package recipe, not
    # just vanilla Ruby source. Signed CI package was rebuilt after release;
    # its BUILDINFO authenticates identical PKGBUILD, not core binary equality.
    for label in ("installer_source","recipe_source","ruby_package","ruby_package_signature"):
        item=meta[label];dst=work/item["name"]
        get(item,dst,cache/"msys2-review/rubyinstaller-package"/item["name"] if cache else None)
    upstream=work/meta["installer_source"]["name"]; recipe=work/meta["recipe_source"]["name"]
    with tarfile.open(upstream) as t:
        base=t.getmembers()[0].name
        lic=t.extractfile(base+"/LICENSE.txt").read()
        add_bytes(bundle,work,"notices/rubyinstaller/LICENSE.txt",lic)
        asc=t.extractfile(base+"/recipes/unpack/appveyor-repo-key.asc").read()
        add_bytes(bundle,work,"signing/rubyinstaller-appveyor.asc",asc)
        with zipfile.ZipFile(artifact) as z:
            assert t.extractfile(base+"/resources/ssl/cacert.pem").read()==z.read("lib/ruby/3.4.0/etc/ssl/cert.pem")
    ri_key=work/"rubyinstaller-key.gpg"
    exact_key(bundle["signing/rubyinstaller-appveyor.asc"],ri_key,meta["ruby_package_signer"],gh)
    ri_pkg=work/meta["ruby_package"]["name"];ri_sig=work/meta["ruby_package_signature"]["name"]
    verify_sig(ri_pkg,ri_sig,ri_key,meta["ruby_package_signer"])
    bundle["signatures/"+ri_sig.name]=ri_sig
    selected=read_selected(ri_pkg,lambda n:n in (".BUILDINFO",".PKGINFO") or n.endswith("/x64-mingw-ucrt/rbconfig.rb"))
    with tarfile.open(recipe) as t:
        b=t.extractfile(t.getmembers()[0].name+"/mingw-w64-ruby34/PKGBUILD").read()
        assert sha(b)==meta["recipe_sha256"]
        assert ("pkgbuild_sha256sum = "+meta["recipe_sha256"]).encode() in selected[".BUILDINFO"]
    with zipfile.ZipFile(artifact) as z:
        assert next(b for n,b in selected.items() if n.endswith("/rbconfig.rb"))==z.read("lib/ruby/3.4.0/x64-mingw-ucrt/rbconfig.rb")
        for i in z.infolist():
            if i.filename.startswith("notices/ruby/") or i.filename=="LICENSE.txt":
                add_bytes(bundle,work,"notices/runtime/"+i.filename,z.read(i))
    for n in (".BUILDINFO",".PKGINFO"):add_bytes(bundle,work,"build/rubyinstaller-package/"+n.lstrip("."),selected[n])
    bundle["source/"+upstream.name]=upstream;bundle["source/"+recipe.name]=recipe
    for f in (PACK/"pack-ruby-windows-review.py",PACK/"ruby-windows-msys2-provenance.json",Path(__file__),ROOT/"scripts/lsp/build_ruby_companion.py"):
        bundle["build/"+f.name]=f
    output=a.out/"RustCode-Ruby-3.4.13-windows-x86_64-source.zip"
    stored_zip(output,bundle)
    print(RUNTIME,(a.out/RUNTIME).stat().st_size,RUNTIME_SHA)
    with output.open("rb") as f:print(output.name,output.stat().st_size,hashlib.file_digest(f,"sha256").hexdigest())
if __name__=="__main__":main()
