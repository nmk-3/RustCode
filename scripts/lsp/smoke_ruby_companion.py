#!/usr/bin/env python3
"""Native Linux release gate, and strict relocation/load-path/capability check."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tarfile

RUNTIME_NAME="RustCode-Ruby-3.4.13-linux-x86_64.tar.gz"
RUNTIME_SHA="e6369ce0913e27ef42196adb3d5e2505ad1a2b4bf34d2af9643f6be11d75d6db"
BOOT=r"""prefix=ARGV.shift
$LOAD_PATH.replace([prefix+'/lib/ruby/3.4.0',prefix+'/lib/ruby/3.4.0/x86_64-linux'])
require 'rubygems'
raise 'not private Ruby' unless RUBY_ENGINE=='ruby' && RUBY_VERSION=='3.4.13' && Gem.default_dir==prefix+'/lib/ruby/gems/3.4.0'
Gem.use_paths(Gem.default_dir,[Gem.default_dir])
gem 'prism','=1.5.3'; gem 'rbs','=3.8.0'; gem 'logger','=1.6.4'; gem 'bundler','=2.6.9'
require 'prism'; require 'rbs'; require 'logger'; require 'bundler'; require 'openssl'; require 'fiddle'; require 'json'
raise 'native parser' unless Prism.parse('x=1').success?
RBS::Parser.parse_signature("class X\nend\n")
raise 'version' unless Logger::VERSION=='1.6.4' && Bundler::VERSION=='2.6.9'
raise 'external load path' unless $LOAD_PATH.all? {|p| p.start_with?(prefix+'/')}
puts 'RUSTCODE_PRIVATE_RUBY_OK'
"""
def main():
    p=argparse.ArgumentParser()
    p.add_argument("directory",type=Path)
    a=p.parse_args()
    archive=a.directory/RUNTIME_NAME
    with archive.open("rb") as f:
        assert hashlib.file_digest(f,"sha256").hexdigest()==RUNTIME_SHA
    # Manifest from builder is checked against exact pinned archive, not used
    # as a separate trust source. Test a fresh prefix including spaces.
    manifest=json.loads((a.directory/"ruby-runtime-manifest.json").read_text())
    root=a.directory/"native smoke moved prefix"
    root.mkdir(mode=0o700)
    home=a.directory/"native-smoke-home"; home.mkdir(mode=0o700)
    expected={}
    with tarfile.open(archive) as t:
        files=t.getmembers()
        assert len(files)==len(manifest["files"])==2535
        for m,pin in zip(files,manifest["files"]):
            assert m.isfile() and m.name==pin["relative"] and m.size==pin["bytes"] and m.offset_data==pin["offset"]
            assert not m.name.startswith("/") and all(x not in ("",".","..") for x in m.name.split("/")) and "\\" not in m.name
            data=t.extractfile(m).read(); assert hashlib.sha256(data).hexdigest()==pin["sha256"]
            dst=root/m.name;dst.parent.mkdir(parents=True,exist_ok=True)
            with dst.open("xb") as f:f.write(data)
            dst.chmod(0o700 if pin["executable"] else 0o600)
            expected[m.name]=pin["sha256"]
    r=root.resolve(); home=home.resolve()
    result=subprocess.run([str(r/"bin/ruby"),"--disable-gems","-I",str(r/"lib/ruby/3.4.0"),"-I",str(r/"lib/ruby/3.4.0/x86_64-linux"),"-E","UTF-8","-e",BOOT,"--",str(r)],
        env={"PATH":"/usr/bin:/bin","HOME":str(home),"LD_LIBRARY_PATH":str(r/"lib"),"OPENSSL_CONF":"/dev/null"},
        cwd=home,stdin=subprocess.DEVNULL,capture_output=True,timeout=15,check=True)
    assert result.stdout==b"RUSTCODE_PRIVATE_RUBY_OK\n"
    after={}
    for f in r.rglob("*"):
        assert not f.is_symlink()
        if f.is_file(): after[f.relative_to(r).as_posix()]=hashlib.sha256(f.read_bytes()).hexdigest()
    assert after==expected
    print("Private relocated Ruby native capability probe PASS, runtime unchanged")
if __name__=="__main__":main()
