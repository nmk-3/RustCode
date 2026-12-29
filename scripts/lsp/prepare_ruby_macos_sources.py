#!/usr/bin/env python3
"""Prepare exact source, licenses and frozen test inputs for target-native Mac CI."""
import argparse, hashlib, json, shutil, subprocess, sys, tarfile
from pathlib import Path
from build_ruby_companion import get, HOSTS, stored_zip, ROOT
HOSTS.update({'rubygems.org'})
PINS = {
 'ruby-3.4.13.tar.xz': ('https://cache.ruby-lang.org/pub/ruby/3.4/ruby-3.4.13.tar.xz',16860020,'6474dff9c02ea685fc44877a4807a27366bf109b176dad182108bb8c96d09589'),
 'openssl-3.5.10.tar.gz': ('https://github.com/openssl/openssl/releases/download/openssl-3.5.10/openssl-3.5.10.tar.gz',53337293,'809c73022dfbda5dc7c6c6908cb838d59cbbace61c02f4e6b5cbf0b3c456ca03'),
 'yaml-0.2.7.tar.gz': ('https://github.com/yaml/libyaml/releases/download/0.2.7/yaml-0.2.7.tar.gz',667781,'0c39256b8be0fc689f5c7bfdea1bc9f3fb1fd648468fd3cc6fd375e09ffb6f13'),
 'ruby-lsp-0.26.11.gem': ('https://rubygems.org/gems/ruby-lsp-0.26.11.gem',151552,'4cc8f1587237ff8c9031680b5491df901a82559eeaa1ae96863ffe700b32583d'),
 'language_server-protocol-3.17.0.6.gem': ('https://rubygems.org/gems/language_server-protocol-3.17.0.6.gem',121856,'5ef2c0c138f8267e1bc631d3328347d354f96724b0af22f2c79516120443b7f0'),
}
FIXTURE = {'frozen-bundle.zip':(472613,'ad7cea557f9761718892ddf79c9e5a53c07380adedad2d879ec7b230e2a1fda9'), 'frozen-bundle.json':(113435,'2513937e657866521b7ad6d5a8bb3dcbc6154431e19d881cd34b2168a8109ef8')}
LICENSES = {'ruby-3.4.13.tar.xz':{'ruby-3.4.13/BSDL':'Ruby-BSDL.txt','ruby-3.4.13/COPYING':'Ruby-COPYING.txt','ruby-3.4.13/LEGAL':'Ruby-LEGAL.txt'}, 'openssl-3.5.10.tar.gz':{'openssl-3.5.10/LICENSE.txt':'OpenSSL-LICENSE.txt'}, 'yaml-0.2.7.tar.gz':{'yaml-0.2.7/License':'libyaml-LICENSE.txt'}}
RECIPES = ['build-ruby-macos-native.sh','package-ruby-macos-native-ci.py','verify-ruby-macos-native-ci.py','prepare_ruby_macos_sources.py','prepare_ruby_frozen_fixture.py','smoke_ruby_windows_lsp.py','build_ruby_companion.py','unpack_ruby_macos_sources.py']
def digest(path):
 if path.is_symlink() or not path.is_file(): raise ValueError(f'Invalid file {path}')
 with path.open('rb') as f: return path.stat().st_size,hashlib.file_digest(f,'sha256').hexdigest()
def validate(directory):
 for name,(_,size,h) in PINS.items():
  if digest(directory/'sources'/name)!=(size,h): raise ValueError(f'Invalid source {name}')
 for name,pin in FIXTURE.items():
  if digest(directory/'tests'/name)!=pin: raise ValueError(f'Invalid fixture {name}')
def prepare(directory,cache):
 directory.mkdir(mode=0o700,parents=False,exist_ok=False)
 for name in ('sources','licenses','tests','recipes'): (directory/name).mkdir(mode=0o700)
 for name,(url,size,h) in PINS.items(): get({'url':url,'bytes':size,'sha256':h},directory/'sources'/name,cache/name if cache else None)
 # Build exact frozen fixture on Ubuntu from independently checked gem bytes.
 fixture=directory.parent/(directory.name+'-fixture-build')
 subprocess.run([sys.executable,str(ROOT/'scripts/lsp/prepare_ruby_frozen_fixture.py'),str(fixture),'--review-cache',str(directory/'sources')],check=True)
 for name in FIXTURE: shutil.copyfile(fixture/name,directory/'tests'/name)
 for tar_name,paths in LICENSES.items():
  with tarfile.open(directory/'sources'/tar_name,'r:*') as t:
   for member,name in paths.items():
    info=t.getmember(member)
    if not info.isfile() or info.size>1024*1024: raise ValueError('Invalid license member')
    (directory/'licenses'/name).write_bytes(t.extractfile(info).read())
 # The runtime recipe resolves inputs beside itself; duplicate text only.
 for name in RECIPES: shutil.copyfile(ROOT/'scripts/lsp'/name,directory/'recipes'/name)
 shutil.copyfile(ROOT/'scripts/lsp/build-ruby-macos-native.sh',directory/'build-ruby-macos-native.sh')
 shutil.copyfile(ROOT/'scripts/lsp/unpack_ruby_macos_sources.py',directory/'unpack.py')
 shutil.copyfile(ROOT/'docs/ruby-macos-native-ci-gate.md',directory/'NOTICE.md')
 shutil.copyfile(ROOT/'packaging/lsp/ruby-lsp-frozen-fixture.json',directory/'recipes/ruby-lsp-frozen-fixture.json')
 (directory/'SHA256SUMS').write_text(''.join(f'{h}  sources/{n}\n' for n,(_,_,h) in PINS.items())+''.join(f'{h}  tests/{n}\n' for n,(_,h) in FIXTURE.items()),encoding='ascii')
 validate(directory)
 print('Exact Mac Ruby source and fixture inputs verified')
def package(directory,runtime,artifact,target):
 validate(directory)
 if target not in ('macos-arm64','macos-x86_64'): raise ValueError('Wrong target')
 # Use actual runner provenance from native runtime, not an old lab notice.
 notice=runtime/'licenses/BUILD-NOTICE.txt'
 if not notice.is_file() or notice.is_symlink() or notice.stat().st_size>16384: raise ValueError('Missing native build notice')
 files={p.relative_to(directory).as_posix():p for p in directory.rglob('*') if p.is_file()}
 if any(p.is_symlink() for p in directory.rglob('*')): raise ValueError('Linked source input')
 files['licenses/BUILD-NOTICE.txt']=notice
 for name in RECIPES:
  if (directory/'recipes'/name).read_bytes()!=(ROOT/'scripts/lsp'/name).read_bytes(): raise ValueError(f'Changed recipe {name}')
 output=artifact/f'RustCode-Ruby-3.4.13-{target}-source.zip'
 stored_zip(output,files)
 print(output.name,digest(output))
def main():
 p=argparse.ArgumentParser(); sub=p.add_subparsers(dest='mode',required=True)
 a=sub.add_parser('prepare');a.add_argument('directory',type=Path);a.add_argument('--review-cache',type=Path)
 b=sub.add_parser('package');b.add_argument('directory',type=Path);b.add_argument('runtime',type=Path);b.add_argument('artifact',type=Path);b.add_argument('target')
 a=p.parse_args()
 if a.mode=='prepare':prepare(a.directory,a.review_cache)
 else:package(a.directory,a.runtime,a.artifact,a.target)
if __name__=='__main__':main()
