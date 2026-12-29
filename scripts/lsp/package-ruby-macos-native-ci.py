import pathlib,hashlib,tarfile,gzip,json,os,re,sys,stat
import subprocess,platform
assert len(sys.argv)==4
target=sys.argv[1]
machines={'macos-arm64':'arm64','macos-x86_64':'x86_64'}
assert target in machines and platform.system()=='Darwin' and platform.machine()==machines[target]
def sysctl(name):
 p=subprocess.run(['/usr/sbin/sysctl','-n',name],capture_output=True,text=True)
 return p.stdout.strip() if p.returncode==0 else None
assert sysctl('sysctl.proc_translated')!='1'
if target=='macos-x86_64':assert sysctl('hw.optional.arm64')!='1'
context_keys={'ci_repository':'GITHUB_REPOSITORY','ci_sha':'GITHUB_SHA','ci_run_id':'GITHUB_RUN_ID','ci_run_attempt':'GITHUB_RUN_ATTEMPT'}
if os.environ.get('GITHUB_ACTIONS')=='true' and os.environ.get('GITHUB_REF_TYPE')=='tag':
 tag=os.environ.get('GITHUB_REF_NAME','');assert re.fullmatch(r'v\d+\.\d+\.\d+',tag) and tuple(map(int,tag[1:].split('.')))>(1,0,1)
 context={k:os.environ.get(v) for k,v in context_keys.items()}
 assert context['ci_repository']=='nmk-3/RustCode' and re.fullmatch(r'[0-9a-f]{40,64}',context['ci_sha'] or '') and (context['ci_run_id'] or '').isdigit() and (context['ci_run_attempt'] or '').isdigit()
 context['ci_tag']=tag;status='target-native-ci-candidate'
else:
 context={k:None for k in context_keys};context['ci_tag']=None;status='unpublished-review-candidate'
root=pathlib.Path(sys.argv[2]).resolve();out=pathlib.Path(sys.argv[3]).resolve()
archive=f'RustCode-Ruby-3.4.13-{target}.tar.gz'
def hashf(f):
 h=hashlib.sha256();size=0
 while b:=f.read(1024*1024):size+=len(b);h.update(b)
 return size,h.hexdigest()
entries={}
seen=set()
for p in root.rglob('*'):
 assert not p.is_symlink(),p
 if not p.is_file():continue
 rel=p.relative_to(root).as_posix()
 assert len(rel)<=1024 and all(len(c)<=160 and c not in ('','.','..') and not c.endswith((' ','.')) and not any(ord(x)<32 or x in '\\:<>"|?*' for x in c) and not re.fullmatch(r'(?i)(con|prn|aux|nul|conin\$|conout\$|com\d|lpt\d)',c.split('.')[0]) for c in rel.split('/')),rel
 assert rel.lower() not in seen,rel;seen.add(rel.lower())
 with p.open('rb') as f:b,h=hashf(f)
 entries[rel]=(b,h,bool(p.stat().st_mode&0o111))
assert 'bin/ruby' in entries and entries['bin/ruby'][2]
dirs={n[:i] for n in entries for i,c in enumerate(n) if c=='/'}
for d in dirs:
 assert d.lower() not in seen,d;seen.add(d.lower())
out.mkdir(parents=True,exist_ok=True)
with (out/archive).open('xb') as raw,gzip.GzipFile(filename='',mode='wb',fileobj=raw,mtime=0,compresslevel=6) as g,tarfile.open(fileobj=g,mode='w|',format=tarfile.USTAR_FORMAT) as t:
 for rel,(b,h,x) in sorted(entries.items()):
  info=tarfile.TarInfo(rel);info.size=b;info.mode=0o700 if x else 0o600;info.uid=info.gid=info.mtime=0
  with (root/rel).open('rb') as f:t.addfile(info,f)
pins=[]
with tarfile.open(out/archive,'r|gz') as t:
 for m in t:
  assert m.isfile() and m.name in entries and m.uid==m.gid==m.mtime==0
  b,h,x=entries[m.name]
  with t.extractfile(m) as f:assert hashf(f)==(b,h)
  assert m.size==b and m.mode==(0o700 if x else 0o600)
  pins.append({'relative':m.name,'bytes':b,'sha256':h,'executable':x,'offset':m.offset_data,'packed_bytes':b,'deflate':False})
assert len(pins)==len(entries)
with (out/archive).open('rb') as f:b,h=hashf(f)
toolchain=[line.removeprefix('Toolchain: ') for line in (root/'licenses/BUILD-NOTICE.txt').read_text().splitlines() if line.startswith('Toolchain: ')]
assert len(toolchain)==1 and len(toolchain[0])<=512
profile='Xcode 26.6 (17F113); ' if target=='macos-arm64' else 'Xcode 16.4 (16F6); '
if status=='target-native-ci-candidate':assert toolchain[0].startswith(profile)
manifest={'schema':1,'target':target,'ruby':'3.4.13','archive':archive,'bytes':b,'sha256':h,'expanded_file_bytes':sum(p['bytes'] for p in pins),'files':pins,'provenance':{'ruby_source_sha256':'6474dff9c02ea685fc44877a4807a27366bf109b176dad182108bb8c96d09589','openssl_source_sha256':'809c73022dfbda5dc7c6c6908cb838d59cbbace61c02f4e6b5cbf0b3c456ca03','libyaml_source_sha256':'0c39256b8be0fc689f5c7bfdea1bc9f3fb1fd648468fd3cc6fd375e09ffb6f13','toolchain':toolchain[0],'runner_macos':subprocess.check_output(['/usr/bin/sw_vers','-productVersion'],text=True).strip(),'frozen_lsp_bundle_sha256':'ad7cea557f9761718892ddf79c9e5a53c07380adedad2d879ec7b230e2a1fda9'},'release_status':status}
manifest['provenance'].update(context)
p=out/(archive+'.manifest.json');p.write_text(json.dumps(manifest,indent=2)+'\n')
print(archive,'bytes',b,'sha256',h,'files',len(pins),'expanded',manifest['expanded_file_bytes'])
with p.open('rb') as f:print('manifest',p.name,hashf(f))
