#!/usr/bin/env python3
"""Verify exact Windows runtime/source pair; no release offer enabled here."""
import argparse,hashlib,re
from pathlib import Path
ROOT=Path(__file__).resolve().parents[2]
MANIFEST_SHA="2e19d534b434b5c816e92ea7e1e0fdc3155c7d0d15db691bedc95ac6adc12bba"
ABI_MARKER=b"native-abi-relocation-exact-tree-pass\n"
LSP_MARKER=b"native-lsp-init-documentSymbol-shutdown-exit0-job-empty-exact-trees-no-project-gemfile-pass\n"
PINS=[
 ('RustCode-Ruby-3.4.13-windows-x86_64.zip',13990976,'2b1bd11b0dcab44ac0cbd06d14bc573e6c30d6151b319b03cad3e5126c731d49'),
 ('RustCode-Ruby-3.4.13-windows-x86_64-source.zip',138466978,'6cfe928ee1b1705f08c41085288df95bb7f96bcf2064a02a86704d564e89e672'),
]
def receipt(tag):
 return (
  "RustCode Ruby Windows companion native proof v1\n"
  f"tag={tag}\n"
  "target=x86_64-pc-windows-msvc\n"
  + "".join(f"{name} {n} {sha}\n" for name,n,sha in PINS)
  + f"manifest.json {MANIFEST_SHA}\n"
  "native=abi,relocation,exact-tree,ruby-lsp-initialize,documentSymbol,shutdown-exit0,job-empty,workspace-gemfile-not-executed\n"
 ).encode("ascii")
def main():
 p=argparse.ArgumentParser();p.add_argument('directory',type=Path);p.add_argument('--tag');p.add_argument('--write-sidecars',action='store_true');p.add_argument('--write-native-proof',type=Path);p.add_argument('--require-native-proof',type=Path);a=p.parse_args()
 if a.tag:
  v=re.findall(r'^version = "(\d+\.\d+\.\d+)"$',(ROOT/'editor/Cargo.toml').read_text(),re.M)
  if len(v)!=1 or a.tag!='v'+v[0] or tuple(map(int,v[0].split('.')))<=(1,0,1):raise SystemExit('Requires exact new stable Cargo tag')
 for name,n,h in PINS:
  f=a.directory/name
  if f.is_symlink() or not f.is_file() or f.stat().st_size!=n:raise SystemExit('Missing/invalid paired asset '+name)
  with f.open('rb') as src:
   if hashlib.file_digest(src,'sha256').hexdigest()!=h:raise SystemExit('Invalid SHA '+name)
  sc=f.with_name(name+'.sha256');data=f'{h}  {name}\n'.encode('ascii')
  if a.write_sidecars and not sc.exists():
   with sc.open('xb') as out:out.write(data)
  if sc.is_symlink() or not sc.is_file() or sc.read_bytes()!=data:raise SystemExit('Invalid SHA sidecar '+name)
  print('Verified',name)
 manifest=a.directory/'manifest.json'
 if not manifest.is_file() or manifest.is_symlink() or hashlib.sha256(manifest.read_bytes()).hexdigest()!=MANIFEST_SHA:
  raise SystemExit('Invalid exact Windows runtime member manifest')
 if a.write_native_proof:
  if not a.tag or (a.directory/'ruby-windows-abi-pass.txt').read_bytes()!=ABI_MARKER or (a.directory/'ruby-windows-lsp-pass.txt').read_bytes()!=LSP_MARKER:raise SystemExit('Native proof requires actual ABI/LSP smoke markers and release tag')
  with a.write_native_proof.open('xb') as f:f.write(receipt(a.tag))
 if a.require_native_proof:
  if not a.tag or a.require_native_proof.is_symlink() or a.require_native_proof.read_bytes()!=receipt(a.tag):raise SystemExit('Invalid/missing exact native Windows proof for release tag')
  print('Verified exact native Windows proof',a.tag)
if __name__=='__main__':main()
