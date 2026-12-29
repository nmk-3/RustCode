#!/usr/bin/env python3
"""Review-only RubyInstaller portable 7z -> deterministic ZIP (not enabled).

Uses the host's libarchive solely at build time on Ubuntu 24.04. Never invokes
the installer, gem, ridk, MSYS2 or package scripts. Not a redistribution gate:
matching MSYS2 native library sources/notices still need independent review.
"""
import argparse
import ctypes as c
import ctypes.util
import hashlib
import json
from pathlib import Path, PurePosixPath
import re
import stat
import struct
import tarfile
import zipfile

INPUT_SHA="228d698c2311dee6207017634faac64a07b7208cdc7a6a50972c4b19d9153a42"
INPUT_SIZE=16051693
SOURCE_SHA="6474dff9c02ea685fc44877a4807a27366bf109b176dad182108bb8c96d09589"
ROOT="rubyinstaller-3.4.13-1-x64/"
MAX_FILE=30*1024*1024
MAX_TOTAL=160*1024*1024

def sha(data):return hashlib.sha256(data).hexdigest()

def safe_name(name):
    p=PurePosixPath(name)
    if p.is_absolute() or not p.parts or len(name)>1024:
        raise ValueError(name)
    for x in name.split("/"):
        stem=x.split(".")[0].upper()
        if not x or x in (".","..") or len(x)>160 or x.endswith(("."," ")) or any(ord(y)<32 or y in '\\:<>"|?*' for y in x):
            raise ValueError(name)
        if stem in {"CON","PRN","AUX","NUL","CONIN$","CONOUT$"} or re.fullmatch(r"(?:COM|LPT)[0-9¹²³]",stem):
            raise ValueError(name)
    return p.as_posix()

def wanted(name):
    if name in ("bin/ruby.exe","bin/x64-ucrt-ruby340.dll","LICENSE.txt"):
        return True
    if name.startswith("bin/ruby_builtin_dlls/"):
        return name.endswith((".dll",".manifest"))
    return name.startswith("lib/ruby/") and not any(x in name for x in ("/gems/3.4.0/doc/","/gems/3.4.0/cache/","/gems/3.4.0/plugins/"))

def unpack(path,add):
    lib=ctypes.util.find_library("archive")
    if not lib:raise RuntimeError("Build-time libarchive required")
    a=c.CDLL(lib)
    P=c.c_void_p;C=c.c_char_p;I=c.c_int;Q=c.c_int64
    for n,r,x in [
        ("archive_read_new",P,[]),("archive_read_support_format_7zip",I,[P]),
        ("archive_read_support_filter_all",I,[P]),("archive_read_open_filename",I,[P,C,c.c_size_t]),
        ("archive_read_next_header",I,[P,c.POINTER(P)]),("archive_entry_pathname",C,[P]),
        ("archive_entry_filetype",I,[P]),("archive_entry_size",Q,[P]),("archive_entry_symlink",C,[P]),("archive_entry_hardlink",C,[P]),
        ("archive_read_data_skip",I,[P]),("archive_read_data",c.c_ssize_t,[P,P,c.c_size_t]),("archive_read_free",I,[P]),
    ]:
        f=getattr(a,n);f.restype=r;f.argtypes=x
    h=a.archive_read_new()
    if not h:raise RuntimeError("libarchive allocation")
    try:
        assert a.archive_read_support_format_7zip(h)==0
        assert a.archive_read_support_filter_all(h)==0
        assert a.archive_read_open_filename(h,str(path).encode(),65536)==0
        e=P(); count=0
        while True:
            code=a.archive_read_next_header(h,c.byref(e))
            if code==1:break
            if code!=0:raise ValueError("Malformed archive")
            count+=1
            if count>40000:raise ValueError("Too many entries")
            name=a.archive_entry_pathname(e).decode("utf-8",errors="strict")
            if not name.startswith(ROOT):raise ValueError("Unexpected root")
            name=name[len(ROOT):]
            kind=a.archive_entry_filetype(e)
            if kind not in (stat.S_IFREG,stat.S_IFDIR) or a.archive_entry_symlink(e) or a.archive_entry_hardlink(e):raise ValueError("Non-regular archive entry")
            if kind==stat.S_IFREG and wanted(name):
                name=safe_name(name); size=a.archive_entry_size(e)
                if not 0<=size<=MAX_FILE:raise ValueError("File size")
                data=bytearray()
                scratch=c.create_string_buffer(65536)
                while len(data)<size:
                    n=a.archive_read_data(h,scratch,min(size-len(data),len(scratch)))
                    if n<=0:raise ValueError("Truncated archive entry")
                    data.extend(scratch.raw[:n])
                if a.archive_read_data(h,scratch,1)!=0:raise ValueError("Oversized archive entry")
                add(name,bytes(data))
            else:
                if a.archive_read_data_skip(h)!=0:raise ValueError("Malformed archive")
    finally:a.archive_read_free(h)

def main():
    p=argparse.ArgumentParser();p.add_argument("--input",required=True,type=Path);p.add_argument("--ruby-source",required=True,type=Path);p.add_argument("--out",required=True,type=Path);a=p.parse_args()
    if a.input.is_symlink() or a.input.stat().st_size!=INPUT_SIZE or sha(a.input.read_bytes())!=INPUT_SHA:
        raise ValueError("Unexpected RubyInstaller bytes")
    if a.ruby_source.is_symlink() or sha(a.ruby_source.read_bytes())!=SOURCE_SHA:raise ValueError("Unexpected Ruby source bytes")
    a.out.mkdir(mode=0o700,exist_ok=False)
    entries={};seen=set();total=0
    def add(name,data):
        nonlocal total
        name=safe_name(name)
        if name.casefold() in seen or len(data)>MAX_FILE:raise ValueError("Duplicate/oversized file")
        seen.add(name.casefold()); entries[name]=data; total+=len(data)
        if total>MAX_TOTAL:raise ValueError("Runtime exceeds size cap")
    unpack(a.input,add)
    with tarfile.open(a.ruby_source) as t:
        for name in ("BSDL","COPYING","COPYING.ja","GPL","LEGAL"):
            add("notices/ruby/"+name,t.extractfile("ruby-3.4.13/"+name).read())
    required=["bin/ruby.exe","bin/x64-ucrt-ruby340.dll","bin/ruby_builtin_dlls/ruby_builtin_dlls.manifest","lib/ruby/3.4.0/x64-mingw-ucrt/rbconfig.rb","lib/ruby/gems/3.4.0/specifications/default/prism-1.5.3.gemspec","lib/ruby/gems/3.4.0/specifications/default/logger-1.6.4.gemspec","lib/ruby/gems/3.4.0/specifications/default/bundler-2.6.9.gemspec","lib/ruby/gems/3.4.0/specifications/rbs-3.8.0.gemspec"]
    for name in required:
        if name not in entries:raise ValueError("Missing required "+name)
    for name in ("bin/ruby.exe","bin/x64-ucrt-ruby340.dll"):
        b=entries[name];assert b[:2]==b"MZ"; pe=struct.unpack_from("<I",b,0x3c)[0];assert b[pe:pe+4]==b"PE\0\0" and struct.unpack_from("<H",b,pe+4)[0]==0x8664
    archive=a.out/"RustCode-Ruby-3.4.13-windows-x86_64-review.zip"
    with zipfile.ZipFile(archive,"x",compression=zipfile.ZIP_DEFLATED,compresslevel=6) as z:
        for name,data in sorted(entries.items()):
            i=zipfile.ZipInfo(name,date_time=(1980,1,1,0,0,0));i.create_system=3;i.external_attr=0o100600<<16;i.compress_type=zipfile.ZIP_DEFLATED
            z.writestr(i,data,compress_type=zipfile.ZIP_DEFLATED,compresslevel=6)
    pins=[]
    with zipfile.ZipFile(archive) as z, archive.open("rb") as stream:
        assert len(z.infolist())==len(entries) and z.testzip() is None
        for i in z.infolist():
            assert z.read(i)==entries[i.filename]
            stream.seek(i.header_offset);h=stream.read(30);assert h[:4]==b"PK\x03\x04"
            names,extra=struct.unpack("<HH",h[26:30])
            pins.append(dict(relative=i.filename,bytes=i.file_size,sha256=sha(entries[i.filename]),executable=i.filename=="bin/ruby.exe",offset=i.header_offset+30+names+extra,packed_bytes=i.compress_size,deflate=True))
    manifest=dict(schema=1,ruby="3.4.13",target="windows-x86_64",archive=archive.name,sha256=sha(archive.read_bytes()),bytes=archive.stat().st_size,expanded_file_bytes=total,files=pins,provenance={"rubyinstaller_sha256":INPUT_SHA,"ruby_source_sha256":SOURCE_SHA},status="review-only-native-smoke-and-corresponding-MSYS2-source-required")
    (a.out/"manifest.json").write_text(json.dumps(manifest,indent=2)+"\n")
    print(archive.name,manifest["bytes"],manifest["sha256"],len(pins),total)
if __name__=="__main__":main()
