#!/usr/bin/env python3
"""Native CI proof generator for exact native Mac ARM64 or Intel Ruby companions.
Never downloads or publishes anything; review-only receipts cannot enable release.
"""
import argparse, hashlib, json, os, pathlib, queue, re, signal, subprocess, tarfile, tempfile, threading, time, zipfile
P=pathlib.Path
VERSION='3.4.13'
TARGETS={'macos-arm64':('arm64','aarch64-apple-darwin',0x0100000c),'macos-x86_64':('x86_64','x86_64-apple-darwin',0x01000007)}
TARGET=MACHINE=TRIPLE=NAME=SOURCE=None
CPU_TYPE=0
def sysctl(name):
 p=subprocess.run(['/usr/sbin/sysctl','-n',name],capture_output=True,text=True,timeout=10)
 return p.stdout.strip() if p.returncode==0 else None
def native_host():
 require(os.uname().sysname=='Darwin' and os.uname().machine==MACHINE,'correct native Mac architecture required')
 require(sysctl('sysctl.proc_translated')!='1','Rosetta/emulation is not native proof')
 if MACHINE=='x86_64':require(sysctl('hw.optional.arm64')!='1','Apple Silicon host cannot prove native Intel runtime')
SOURCE_PINS={
 'sources/ruby-3.4.13.tar.xz':(16860020,'6474dff9c02ea685fc44877a4807a27366bf109b176dad182108bb8c96d09589'),
 'sources/openssl-3.5.10.tar.gz':(53337293,'809c73022dfbda5dc7c6c6908cb838d59cbbace61c02f4e6b5cbf0b3c456ca03'),
 'sources/yaml-0.2.7.tar.gz':(667781,'0c39256b8be0fc689f5c7bfdea1bc9f3fb1fd648468fd3cc6fd375e09ffb6f13'),
 'sources/ruby-lsp-0.26.11.gem':(151552,'4cc8f1587237ff8c9031680b5491df901a82559eeaa1ae96863ffe700b32583d'),
 'sources/language_server-protocol-3.17.0.6.gem':(121856,'5ef2c0c138f8267e1bc631d3328347d354f96724b0af22f2c79516120443b7f0'),
 'tests/frozen-bundle.zip':(472613,'ad7cea557f9761718892ddf79c9e5a53c07380adedad2d879ec7b230e2a1fda9'),
 'tests/frozen-bundle.json':(113435,'2513937e657866521b7ad6d5a8bb3dcbc6154431e19d881cd34b2168a8109ef8'),
}
def digest(stream):
 h=hashlib.sha256();n=0
 while b:=stream.read(1024*1024):n+=len(b);h.update(b)
 return n,h.hexdigest()
def file_digest(path):
 if path.is_symlink() or not path.is_file():raise ValueError('not a regular file: '+str(path))
 with path.open('rb') as f:return digest(f)
def require(cond,msg):
 if not cond:raise ValueError(msg)
def name_ok(name):
 if not isinstance(name,str) or len(name)>1024:return False
 for c in name.split('/'):
  if not c or c in ('.','..') or len(c)>160 or c.endswith((' ','.')) or any(ord(x)<32 or x in '\\:<>"|?*' for x in c):return False
  if re.fullmatch(r'(?i)(con|prn|aux|nul|conin\$|conout\$|com\d|lpt\d)',c.split('.')[0]):return False
 return True
def write_verified(root,name,src,expected,exe):
 require(name_ok(name),'unsafe pin '+name)
 out=root/name;out.parent.mkdir(mode=0o700,parents=True,exist_ok=True)
 h=hashlib.sha256();n=0
 with out.open('xb') as o:
  while b:=src.read(1024*1024):
   n+=len(b);require(n<=expected[0],'oversized '+name);h.update(b);o.write(b)
 require((n,h.hexdigest())==expected,'hash mismatch '+name);out.chmod(0o700 if exe else 0o600)
def read_small(path, limit):
 require(path.stat().st_size<=limit,'oversize metadata')
 return json.loads(path.read_bytes())
def extract_runtime(archive,manifest,root):
 m=read_small(manifest,2*1024*1024);ab,ah=file_digest(archive)
 require(archive.name==NAME and m.get('schema')==1 and m.get('target')==TARGET and m.get('ruby')==VERSION and m.get('archive')==NAME,'manifest target/version')
 require(m.get('bytes')==ab and m.get('sha256')==ah and 0<ab<=128*1024*1024,'archive hash/size')
 rows=m['files'];require(0<len(rows)<=10000,'file count')
 pins={};dirs=set();total=0;last=0
 for r in rows:
  n=r['relative'];b=r['bytes'];h=r['sha256'];x=r['executable'];o=r['offset']
  require(name_ok(n) and n not in pins and isinstance(b,int) and 0<=b<=512*1024*1024 and isinstance(x,bool) and re.fullmatch('[0-9a-f]{64}',h),'invalid file pin')
  require(isinstance(o,int) and o>=last and o+b<2*1024*1024*1024 and r['packed_bytes']==b and r['deflate'] is False,'invalid file range')
  last=o+b;total+=b;pins[n]=(b,h,x,o)
  dirs.update(n[:i] for i,c in enumerate(n) if c=='/')
 require(total==m['expanded_file_bytes'] and total<=512*1024*1024 and 'bin/ruby' in pins and pins['bin/ruby'][2],'invalid tree total')
 all_names=list(pins)+list(dirs);require(len({n.casefold() for n in all_names})==len(all_names),'case/type collision')
 seen=set()
 with tarfile.open(archive,'r|gz') as t:
  for a in t:
   n=a.name;require(n in pins and n not in seen and a.isfile(),'unexpected archive entry')
   b,h,x,o=pins[n];require(a.size==b and a.offset_data==o and a.mode==(0o700 if x else 0o600),'range/mode mismatch')
   with t.extractfile(a) as f:write_verified(root,n,f,(b,h),x)
   seen.add(n)
 require(seen==pins.keys(),'missing runtime pins')
 return m,{n:p[:3] for n,p in pins.items()}
def extract_test_bundle(source,root,tmp):
 require(source.name==SOURCE,'wrong source basename')
 with zipfile.ZipFile(source) as z:
  seen=set()
  for m in z.infolist():
   if m.is_dir():continue
   require(name_ok(m.filename) and m.filename not in seen and (m.external_attr>>16)&0o170000 in (0,0o100000),'unexpected source link/path')
   seen.add(m.filename)
  for n,expected in SOURCE_PINS.items():
   require(n in seen,'missing source pin '+n)
   with z.open(n) as f:require(digest(f)==expected,'source pin mismatch '+n)
  for n in ('tests/frozen-bundle.zip','tests/frozen-bundle.json'):
   with z.open(n) as f:write_verified(tmp,n.split('/')[-1],f,SOURCE_PINS[n],False)
 j=read_small(tmp/'frozen-bundle.json',512*1024);entries={p['relative']:p for p in j['files']}
 require(len(entries)==486,'frozen gem count');seen=set()
 with zipfile.ZipFile(tmp/'frozen-bundle.zip') as z:
  for m in z.infolist():
   if m.is_dir():continue
   n=m.filename;require(n in entries and n not in seen and (m.external_attr>>16)&0o170000 in (0,0o100000),'unexpected gem entry')
   p=entries[n]
   with z.open(m) as f:write_verified(root,n,f,(p['bytes'],p['sha256']),bool(p.get('executable',False)))
   seen.add(n)
 require(seen==entries.keys(),'missing gem pins')
 return {n:(p['bytes'],p['sha256'],bool(p.get('executable',False))) for n,p in entries.items()}
def tree_check(root,pins):
 actual={}
 for p in root.rglob('*'):
  require(not p.is_symlink(),'unexpected link')
  if p.is_file():
   n=p.relative_to(root).as_posix();actual[n]=(*file_digest(p),bool(p.stat().st_mode&0o111))
 require(actual==pins,'runtime/gem tree changed')
def loader_audit(runtime,developer):
 tool=developer/'Toolchains/XcodeDefault.xctoolchain/usr/bin/otool'
 require(tool.is_file(),'missing existing Xcode otool')
 magic={bytes.fromhex(x) for x in ['cffaedfe','feedfacf','cefaedfe','feedface','cafebabe','bebafeca','cafebabf','bfbafeca']};count=0
 for p in runtime.rglob('*'):
  if not p.is_file():continue
  with p.open('rb') as f:header=f.read(8)
  m=header[:4]
  if m not in magic:continue
  require(m in (bytes.fromhex('cffaedfe'),bytes.fromhex('feedfacf')),'only thin native 64-bit Mach-O is accepted')
  endian='little' if m==bytes.fromhex('cffaedfe') else 'big'
  require(int.from_bytes(header[4:8],endian)==CPU_TYPE,'Mach-O CPU mismatch')
  count+=1
  for line in subprocess.check_output([str(tool),'-L',str(p)],text=True,timeout=20).splitlines()[1:]:
   name=line.strip().split(' (compatibility version')[0]
   if not name or name.startswith(('/usr/lib/','/System/Library/')):continue
   require(name.startswith(('@loader_path/','@executable_path/')),'unexpected loader '+name)
   base=p.parent if name.startswith('@loader_path/') else runtime/'bin'
   resolved=(base/name.split('/',1)[1]).resolve();require(resolved.is_relative_to(runtime) and resolved.exists(),'loader escape')
  load=subprocess.check_output([str(tool),'-l',str(p)],text=True,timeout=20)
  versions=[]
  for block in load.split('Load command '):
   require('cmd LC_RPATH' not in block,'unexpected RPATH')
   if 'cmd LC_BUILD_VERSION' in block:
    r=re.search(r'minos (\S+)',block);require(r is not None,'missing minos');versions.append(r.group(1))
   elif 'cmd LC_VERSION_MIN_MACOSX' in block:
    r=re.search(r'version (\S+)',block);require(r is not None,'missing min macOS');versions.append(r.group(1))
  require(versions and all(tuple(map(int,v.split('.')))+(0,)*(3-len(v.split('.')))==(14,0,0) for v in versions),'expected exact macOS14.0 deployment')
 require(count>0,'no native runtime Mach-O');return count
def snapshot_home(real):
 out={}
 for path in [real/'.gem',real/'.bundle',real/'.ruby-lsp',real/'Library/Caches/Ruby',real/'Library/Caches/ruby',real/'Library/Application Support/Ruby',real/'.config/ruby',real/'.local/share/gem']:
  if not path.exists():continue
  for p in [path,*path.rglob('*')]:
   try:s=p.lstat();out[str(p)]=(s.st_mode,s.st_size,s.st_mtime_ns)
   except OSError:pass
 return out
def lsp(runtime,gems,state,work):
 for n in ['cache','config','data','tmp']:(state/n).mkdir(mode=0o700)
 f=work/'greeting.rb';f.write_text('class Greeting\n  def message\n    "RustCode"\n  end\nend\n')
 env={'HOME':str(state),'TMPDIR':str(state/'tmp'),'PATH':str(runtime/'bin')+':/usr/bin:/bin','LANG':'en_US.UTF-8','XDG_CACHE_HOME':str(state/'cache'),'XDG_CONFIG_HOME':str(state/'config'),'XDG_DATA_HOME':str(state/'data'),'GEM_HOME':str(gems),'GEM_PATH':str(gems)+':'+str(runtime/'lib/ruby/gems/3.4.0'),'BUNDLE_GEMFILE':str(gems/'Gemfile'),'BUNDLE_FROZEN':'true','BUNDLE_IGNORE_CONFIG':'true','BUNDLE_DISABLE_VERSION_CHECK':'true','BUNDLE_USER_HOME':str(state/'bundle'),'BUNDLE_USER_CACHE':str(state/'bundle/cache')}
 ruby=runtime/'bin/ruby'
 code='require "rbconfig"; require "openssl"; require "psych"; require "rubygems"; require "json"; puts JSON.generate({ruby:RUBY_VERSION,prefix:RbConfig::CONFIG["prefix"],arch:RbConfig::CONFIG["arch"],openssl:OpenSSL::OPENSSL_LIBRARY_VERSION,yaml:Psych.libyaml_version,gemdir:Gem.default_dir,load:$LOAD_PATH,versions:%w[bundler logger prism rbs].to_h{|n|[n,Gem::Specification.find_all_by_name(n).map{|s|s.version.to_s}.sort.uniq]}})'
 v=json.loads(subprocess.check_output([str(ruby),'-e',code],env=env,cwd=work,text=True,timeout=20))
 require(v['ruby']==VERSION and P(v['prefix']).resolve()==runtime and re.fullmatch(re.escape(MACHINE)+r'-darwin\d+',v['arch']) and '3.5.10' in v['openssl'] and v['yaml']==[0,2,7] and P(v['gemdir']).resolve().is_relative_to(runtime),'moved Ruby/native libraries')
 require(all(P(p).resolve().is_relative_to(runtime) for p in v['load']),'non-runtime Ruby load path')
 for k,n in {'bundler':'2.6.9','logger':'1.6.4','prism':'1.5.3','rbs':'3.8.0'}.items():require(n in v['versions'][k],'native gem mismatch '+k)
 std=runtime/'lib/ruby/3.4.0';arch=v['arch']
 boot="prefix=ARGV.shift; $LOAD_PATH.replace([prefix+'/lib/ruby/3.4.0',prefix+'/lib/ruby/3.4.0/"+arch+"']); require 'rubygems'; require 'bundler/setup'; $0=ARGV.shift; load $0"
 cmd=[str(ruby),'--disable-gems','-I',str(std),'-I',str(std/arch),'-E','UTF-8','-e',boot,'--',str(runtime),str(gems/'gems/ruby-lsp-0.26.11/exe/ruby-lsp')]
 q=queue.Queue()
 def group(pid):
  return [l for l in subprocess.check_output(['/bin/ps','-axo','pid=,pgid=,stat='],text=True).splitlines() if len(l.split())>=3 and l.split()[1]==str(pid) and not l.split()[2].startswith('Z')]
 with (state/'lsp.stderr').open('wb') as err:
  p=subprocess.Popen(cmd,env=env,cwd=work,stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=err,start_new_session=True)
  def reader():
   try:
    while (line:=p.stdout.readline()):
     if not line.lower().startswith(b'content-length:'):continue
     n=int(line.split(b':')[1]);require(0<n<=16*1024*1024,'LSP oversized')
     while p.stdout.readline() not in (b'\r\n',b'\n',b''):pass
     q.put(json.loads(p.stdout.read(n)))
   except Exception as e:q.put({'read_error':repr(e)})
  threading.Thread(target=reader,daemon=True).start()
  def send(msg):
   raw=json.dumps({'jsonrpc':'2.0'}|msg).encode();p.stdin.write(b'Content-Length: '+str(len(raw)).encode()+b'\r\n\r\n'+raw);p.stdin.flush()
  def response(want):
   end=time.monotonic()+45
   while time.monotonic()<end:
    try:m=q.get(timeout=.5)
    except queue.Empty:
     require(p.poll() is None,'LSP process exited before response');continue
    require('read_error' not in m,'LSP reader '+str(m))
    if m.get('id')==want and 'method' not in m:return m
    if 'id' in m and 'method' in m:send({'id':m['id'],'result':None})
   raise TimeoutError('LSP response timeout')
  try:
   start=time.monotonic();send({'id':1,'method':'initialize','params':{'processId':os.getpid(),'rootUri':work.as_uri(),'capabilities':{'textDocument':{'documentSymbol':{'hierarchicalDocumentSymbolSupport':True}}},'workspaceFolders':[{'uri':work.as_uri(),'name':'fixture'}]}})
   r=response(1);cap=len(r.get('result',{}).get('capabilities',{}));require(cap>0,'LSP init');elapsed=round(time.monotonic()-start,3)
   send({'method':'initialized','params':{}});send({'method':'textDocument/didOpen','params':{'textDocument':{'uri':f.as_uri(),'languageId':'ruby','version':1,'text':f.read_text()}}});send({'id':2,'method':'textDocument/documentSymbol','params':{'textDocument':{'uri':f.as_uri()}}})
   r=response(2);symbols=r.get('result',[]);require(any(x.get('name')=='Greeting' and any(c.get('name')=='message' for c in x.get('children',[])) for x in symbols),'missing actual Ruby symbols')
   send({'id':3,'method':'shutdown','params':None});require(response(3).get('result') is None,'shutdown result');send({'method':'exit'});p.stdin.close();p.wait(timeout=20);require(p.returncode==0 and not group(p.pid),'LSP exit/group cleanup')
  finally:
   if p.poll() is None:os.killpg(p.pid,signal.SIGTERM);p.wait(timeout=10)
 return {'native_arch':arch,'ruby':v['ruby'],'openssl':v['openssl'],'libyaml':v['yaml'],'init_capabilities':cap,'init_seconds':elapsed,'document_symbols':['Greeting','message'],'exit_code':0,'remaining_group_processes':0}
def ci_context(review):
 keys={'ci_repository':'GITHUB_REPOSITORY','ci_sha':'GITHUB_SHA','ci_run_id':'GITHUB_RUN_ID','ci_run_attempt':'GITHUB_RUN_ATTEMPT'}
 if review:return {k:None for k in keys}
 ctx={k:os.environ.get(v) for k,v in keys.items()}
 require(ctx['ci_repository']=='nmk-3/RustCode' and re.fullmatch(r'[0-9a-f]{40,64}',ctx['ci_sha'] or '') and (ctx['ci_run_id'] or '').isdigit() and (ctx['ci_run_attempt'] or '').isdigit(),'missing/invalid same-repository CI context')
 return ctx
def main():
 global TARGET,MACHINE,TRIPLE,CPU_TYPE,NAME,SOURCE
 a=argparse.ArgumentParser();a.add_argument('--target',choices=TARGETS,required=True);a.add_argument('--archive',type=P,required=True);a.add_argument('--manifest',type=P,required=True);a.add_argument('--source',type=P,required=True);a.add_argument('--developer-dir',type=P,required=True);a.add_argument('--proof',type=P,required=True);a.add_argument('--tag');a.add_argument('--review-only',action='store_true');args=a.parse_args()
 TARGET=args.target;MACHINE,TRIPLE,CPU_TYPE=TARGETS[TARGET];NAME=f'RustCode-Ruby-{VERSION}-{TARGET}.tar.gz';SOURCE=f'RustCode-Ruby-{VERSION}-{TARGET}-source.zip';native_host()
 if not args.review_only:
  require(os.environ.get('GITHUB_ACTIONS')=='true' and os.environ.get('GITHUB_REF_TYPE')=='tag' and os.environ.get('GITHUB_REF_NAME')==args.tag and args.tag is not None and re.fullmatch(r'v\d+\.\d+\.\d+',args.tag),'release gate requires same-tag native CI')
  require(tuple(map(int,args.tag[1:].split('.')))>(1,0,1),'existing release tag prohibited')
 else:require(args.tag is None,'review cannot claim release tag')
 context=ci_context(args.review_only)
 archive=args.archive.resolve(strict=True);manifest=args.manifest.resolve(strict=True);source=args.source.resolve(strict=True)
 ab,ah=file_digest(archive);mb,mh=file_digest(manifest);sb,sh=file_digest(source);real=P.home();before=snapshot_home(real)
 with tempfile.TemporaryDirectory(prefix='rustcode ruby companion verification ') as d:
  tmp=P(d).resolve();runtime=tmp/'runtime path spaces';gems=tmp/'private gems';state=tmp/'private home spaces';work=tmp/'trusted fixture'
  for p in (runtime,gems,state,work):p.mkdir(mode=0o700)
  m,pins=extract_runtime(archive,manifest,runtime);gem_pins=extract_test_bundle(source,gems,tmp)
  if not args.review_only:
   profile='Xcode 26.6 (17F113); ' if TARGET=='macos-arm64' else 'Xcode 16.4 (16F6); '
   toolchain=m.get('provenance',{}).get('toolchain','');require(toolchain.startswith(profile) and len(toolchain)<=512,'wrong approved Xcode profile')
   require(m.get('release_status')=='target-native-ci-candidate' and m.get('provenance',{}).get('ci_tag')==args.tag and all(m.get('provenance',{}).get(k)==v for k,v in context.items()),'manifest not generated in same native CI context')
  count=loader_audit(runtime,args.developer_dir.resolve(strict=True));proof=lsp(runtime,gems,state,work)
  tree_check(runtime,pins);tree_check(gems,gem_pins);require(snapshot_home(real)==before,'actual user gem/profile changes')
  proof.update({'mach_o_files':count,'native_machine':MACHINE,'mach_o_cpu_type':CPU_TYPE,'deployment_target':'14.0','loader_violations':0,'runtime_files':len(pins),'gem_files':len(gem_pins),'real_home_changes':0})
 receipt={'schema':1,'target':TARGET,'target_triple':TRIPLE,'ruby':VERSION,'release_eligible':not args.review_only,'tag':args.tag,'archive':NAME,'archive_bytes':ab,'archive_sha256':ah,'manifest_sha256':mh,'manifest_bytes':mb,'source_archive':SOURCE,'source_bytes':sb,'source_sha256':sh,'native':proof}|context
 with args.proof.open('x') as f:json.dump(receipt,f,indent=2);f.write('\n')
 print(json.dumps(receipt,indent=2))
if __name__=='__main__':main()
