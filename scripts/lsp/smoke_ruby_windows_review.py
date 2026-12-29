#!/usr/bin/env python3
"""Hosted Windows review gate; never activates an installer offer."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import zipfile

NAME="RustCode-Ruby-3.4.13-windows-x86_64-review.zip"
RELEASE_NAME="RustCode-Ruby-3.4.13-windows-x86_64.zip"
SIZE=13990976
SHA="2b1bd11b0dcab44ac0cbd06d14bc573e6c30d6151b319b03cad3e5126c731d49"
BOOT=r"""prefix=File.realpath(ARGV.shift)
$LOAD_PATH.replace([prefix+'/lib/ruby/3.4.0',prefix+'/lib/ruby/3.4.0/x64-mingw-ucrt'])
require 'rubygems'
raise 'wrong Ruby' unless RUBY_ENGINE=='ruby' && RUBY_VERSION=='3.4.13' && File.realpath(Gem.default_dir).casecmp?(prefix+'/lib/ruby/gems/3.4.0')
Gem.use_paths(Gem.default_dir,[Gem.default_dir])
gem 'prism','=1.5.3'; gem 'rbs','=3.8.0'; gem 'logger','=1.6.4'; gem 'bundler','=2.6.9'
require 'prism'; require 'rbs'; require 'logger'; require 'bundler'; require 'openssl'; require 'fiddle'; require 'json'
raise 'native parser' unless Prism.parse('x=1').success?
RBS::Parser.parse_signature("class X\nend\n")
raise 'version' unless Logger::VERSION=='1.6.4' && Bundler::VERSION=='2.6.9'
raise 'external load path' unless $LOAD_PATH.all? {|p| File.expand_path(p).downcase.start_with?(prefix.downcase+'/')}
puts 'RUSTCODE_PRIVATE_RUBY_OK'
"""
def main():
    p=argparse.ArgumentParser(); p.add_argument("directory",type=Path); a=p.parse_args()
    if os.name!="nt":raise SystemExit("Requires native Windows runner")
    a.directory=a.directory.resolve(); archive=a.directory/(RELEASE_NAME if (a.directory/RELEASE_NAME).is_file() else NAME)
    assert archive.stat().st_size==SIZE
    with archive.open("rb") as f:assert hashlib.file_digest(f,"sha256").hexdigest()==SHA
    manifest=json.loads((a.directory/"manifest.json").read_text())
    root=a.directory/"moved Ruby runtime"; root.mkdir()
    home=a.directory/"private-home";home.mkdir()
    expected={}
    with zipfile.ZipFile(archive) as z:
        entries=z.infolist()
        assert len(entries)==len(manifest["files"])==2522
        for i,pin in zip(entries,manifest["files"]):
            assert not i.is_dir() and i.filename==pin["relative"] and i.file_size==pin["bytes"]
            assert not i.filename.startswith("/") and all(x not in ("",".","..") for x in i.filename.split("/")) and "\\" not in i.filename and ":" not in i.filename
            b=z.read(i); assert hashlib.sha256(b).hexdigest()==pin["sha256"]
            dest=root/i.filename;dest.parent.mkdir(parents=True,exist_ok=True)
            with dest.open("xb") as f:f.write(b)
            expected[i.filename]=pin["sha256"]
    system=Path(os.environ["SystemRoot"]).resolve()
    env={"PATH":str(root/"bin")+os.pathsep+str(system/"System32"),"SystemRoot":str(system),"WINDIR":str(system),
         "HOME":str(home),"USERPROFILE":str(home),"APPDATA":str(home),"LOCALAPPDATA":str(home),"TEMP":str(home),"TMP":str(home),
         "NoDefaultCurrentDirectoryInExePath":"1",
         "OPENSSL_CONF":"NUL","OPENSSL_MODULES":str(root/"lib/ruby/3.4.0/lib/ossl-modules"),
         "SSL_CERT_FILE":str(root/"lib/ruby/3.4.0/etc/ssl/cert.pem")}
    cmd=[str(root/"bin/ruby.exe"),"--disable-gems","-I",str(root/"lib/ruby/3.4.0"),"-I",str(root/"lib/ruby/3.4.0/x64-mingw-ucrt"),"-E","UTF-8","-e",BOOT,"--",root.as_posix()]
    result=subprocess.run(cmd,env=env,cwd=home,stdin=subprocess.DEVNULL,capture_output=True,timeout=20,check=True,creationflags=subprocess.CREATE_NO_WINDOW)
    assert result.stdout.replace(b"\r\n",b"\n")==b"RUSTCODE_PRIVATE_RUBY_OK\n",(result.stdout,result.stderr)
    after={}
    for f in root.rglob("*"):
        assert not f.is_symlink()
        if f.is_file():after[f.relative_to(root).as_posix()]=hashlib.sha256(f.read_bytes()).hexdigest()
    assert after==expected
    with (a.directory/"ruby-windows-abi-pass.txt").open("xb") as f:
        f.write(b"native-abi-relocation-exact-tree-pass\n")
    print("Native Windows private Ruby capability probe PASS; runtime unchanged")
if __name__=="__main__":main()
