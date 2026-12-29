#!/usr/bin/env python3
"""Reverify the exact native Ruby companion set on any release packaging runner."""
import argparse, hashlib, json, os, re
from pathlib import Path

def require(ok,msg):
 if not ok: raise ValueError(msg)
def read(path,limit):
 require(path.is_file() and not path.is_symlink() and 0<path.stat().st_size<=limit,'Missing/invalid metadata '+path.name)
 return json.loads(path.read_bytes())
def digest(path,limit):
 require(path.is_file() and not path.is_symlink() and 0<path.stat().st_size<=limit,'Missing/invalid asset '+path.name)
 with path.open('rb') as f: return path.stat().st_size,hashlib.file_digest(f,'sha256').hexdigest()
def main():
 p=argparse.ArgumentParser();p.add_argument('directory',type=Path);p.add_argument('--target',required=True,choices=['macos-arm64','macos-x86_64']);p.add_argument('--tag',required=True);p.add_argument('--write-sidecars',action='store_true');a=p.parse_args()
 tag=a.tag;require(re.fullmatch(r'v\d+\.\d+\.\d+',tag) and tuple(map(int,tag[1:].split('.')))>(1,0,1),'new stable tag required')
 cargo=Path(__file__).resolve().parents[2]/'editor/Cargo.toml';versions=re.findall(r'^version = "(\d+\.\d+\.\d+)"$',cargo.read_text(),re.M)
 require(versions==[tag[1:]],'Cargo version/tag mismatch')
 require(os.environ.get('GITHUB_ACTIONS')=='true' and os.environ.get('GITHUB_REF_TYPE')=='tag' and os.environ.get('GITHUB_REF_NAME')==tag,'same release run required')
 ctx={k:os.environ.get(v) for k,v in {'ci_repository':'GITHUB_REPOSITORY','ci_sha':'GITHUB_SHA','ci_run_id':'GITHUB_RUN_ID','ci_run_attempt':'GITHUB_RUN_ATTEMPT'}.items()}
 require(ctx['ci_repository']=='nmk-3/RustCode' and re.fullmatch(r'[0-9a-f]{40,64}',ctx['ci_sha'] or '') and (ctx['ci_run_id'] or '').isdigit() and (ctx['ci_run_attempt'] or '').isdigit(),'wrong CI identity')
 base=f'RustCode-Ruby-3.4.13-{a.target}';rt=a.directory/(base+'.tar.gz');src=a.directory/(base+'-source.zip');manifest=a.directory/(base+'.tar.gz.manifest.json');proof=a.directory/(base+'.native-proof.json')
 rb,rh=digest(rt,128*1024**2);sb,sh=digest(src,512*1024**2);mb,mh=digest(manifest,2*1024**2);m=read(manifest,2*1024**2);r=read(proof,64*1024)
 triple='aarch64-apple-darwin' if a.target=='macos-arm64' else 'x86_64-apple-darwin';machine='arm64' if a.target=='macos-arm64' else 'x86_64';cpu=16777228 if machine=='arm64' else 16777223
 expected={'schema':1,'target':a.target,'target_triple':triple,'ruby':'3.4.13','release_eligible':True,'tag':tag,'archive':rt.name,'archive_bytes':rb,'archive_sha256':rh,'manifest_sha256':mh,'manifest_bytes':mb,'source_archive':src.name,'source_bytes':sb,'source_sha256':sh}|ctx
 require(all(r.get(k)==v for k,v in expected.items()),'mismatched native release proof')
 require(m.get('schema')==1 and m.get('target')==a.target and m.get('archive')==rt.name and m.get('ruby')=='3.4.13' and m.get('bytes')==rb and m.get('sha256')==rh and m.get('release_status')=='target-native-ci-candidate' and m.get('provenance',{}).get('ci_tag')==tag and all(m['provenance'].get(k)==v for k,v in ctx.items()),'mismatched native manifest')
 profile='Xcode 26.6 (17F113); ' if a.target=='macos-arm64' else 'Xcode 16.4 (16F6); '
 require(m.get('provenance',{}).get('toolchain','').startswith(profile),'wrong approved Xcode profile')
 n=r.get('native',{}); require(n.get('native_machine')==machine and n.get('mach_o_cpu_type')==cpu and n.get('deployment_target')=='14.0' and n.get('ruby')=='3.4.13' and n.get('openssl','').startswith('OpenSSL 3.5.10') and n.get('libyaml')==[0,2,7] and n.get('init_capabilities',0)>0 and n.get('document_symbols')==['Greeting','message'] and n.get('exit_code')==0 and n.get('remaining_group_processes')==0 and n.get('mach_o_files',0)>0 and n.get('loader_violations')==0 and n.get('runtime_files')==len(m.get('files',[])) and n.get('gem_files')==486 and n.get('real_home_changes')==0,'missing native ABI/LSP proof')
 for f,h in [(rt,rh),(src,sh)]:
  side=f.with_name(f.name+'.sha256'); data=f'{h}  {f.name}\n'.encode('ascii')
  if a.write_sidecars and not side.exists():
   with side.open('xb') as out: out.write(data)
  require(side.is_file() and not side.is_symlink() and side.stat().st_size==len(data) and side.read_bytes()==data,'mismatched sidecar '+f.name)
 print('Verified matching same-tag target-native Mac Ruby runtime/source/manifest/proof',a.target)
if __name__=='__main__':main()
