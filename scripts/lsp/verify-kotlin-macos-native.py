#!/usr/bin/env python3
"""Native macOS Kotlin LSP proof; no download, installation or publication.
Future Intel eligibility requires this exact target-native CI receipt.
"""
import argparse,hashlib,json,os,pathlib,posixpath,queue,re,signal,struct,subprocess,tempfile,threading,time,zipfile
P=pathlib.Path
VERSION='271.6135.0'
TARGETS={
 'macos-arm64':('arm64','aarch64-apple-darwin',0x0100000c,'https://download.jetbrains.com/language-server/kotlin-server/271.6135.0/kotlin-server-271.6135.0-aarch64.sit',370558528,'12292300886d9c796b7fa85aebf9d20ad48817777f5e236c287f0a3bb092cb9e',887,221,1210064081),
 'macos-x86_64':('x86_64','x86_64-apple-darwin',0x01000007,'https://download.jetbrains.com/language-server/kotlin-server/271.6135.0/kotlin-server-271.6135.0.sit',372512259,'cce783ac0fc597393cbe50b5fc932be447ce08416f7e128ab966d55b3bf9cc5f',886,221,1212025401),
}
def req(c,m):
 if not c:raise ValueError(m)
def digest(f):
 h=hashlib.sha256();n=0
 while b:=f.read(1024*1024):h.update(b);n+=len(b)
 return n,h.hexdigest()
def file_digest(p):
 req(p.is_file() and not p.is_symlink(),'not regular '+str(p))
 with p.open('rb') as f:return digest(f)
def sysctl(n):
 p=subprocess.run(['/usr/sbin/sysctl','-n',n],capture_output=True,text=True,timeout=10)
 return p.stdout.strip() if p.returncode==0 else None
def safe(n):
 return len(n)<=1024 and all(c and len(c)<=160 and c not in ('.','..') and not c.endswith((' ','.')) and not any(ord(x)<32 or x in '\\:<>"|?*' for x in c) and not re.fullmatch(r'(?i)(con|prn|aux|nul|conin\$|conout\$|com\d|lpt\d)',c.split('.')[0]) for c in n.split('/'))
def write(root,n,f,pin):
 req(safe(n),'unsafe output pin');out=root/n;out.parent.mkdir(mode=0o700,parents=True,exist_ok=True)
 h=hashlib.sha256();size=0
 with out.open('xb') as w:
  while b:=f.read(1024*1024):
   size+=len(b);req(size<=pin[0],'oversized pin');h.update(b);w.write(b)
 req((size,h.hexdigest())==pin[:2],'file digest '+n);out.chmod(0o700 if pin[2] else 0o600)
def extract(archive,reg_file,alias_file,root,expected):
 _,_,_,_,bytes_,sha,regular_count,alias_count,tree=expected
 req(file_digest(archive)==(bytes_,sha),'official archive hash/size')
 regs={};aliases={};total=0
 for row in reg_file.read_text(encoding='utf-8').splitlines():
  n,b,h,x,o,c,d=row.split('\t');req(safe(n) and n not in regs and re.fullmatch('[0-9a-f]{64}',h) and x in ('0','1') and d in ('0','1'),'invalid file pin')
  regs[n]=(int(b),h,int(x),int(o),int(c),int(d));total+=int(b)
 for row in alias_file.read_text(encoding='utf-8').splitlines():
  n,b,h,x,src=row.split('\t');req(safe(n) and n not in regs and n not in aliases and src in regs and (int(b),h,int(x))==regs[src][:3],'invalid alias pin')
  aliases[n]=(int(b),h,int(x),src);total+=int(b)
 req(len(regs)==regular_count and len(aliases)==alias_count and total==tree,'pinned manifest count/expanded size')
 dirs={n[:i] for n in (*regs,*aliases) for i,ch in enumerate(n) if ch=='/'}
 names=list(regs)+list(aliases)+list(dirs);req(len(names)==len({n.casefold() for n in names}),'case/type collision')
 seen=set();raw_alias={}
 with zipfile.ZipFile(archive) as z,archive.open('rb') as raw:
  for m in z.infolist():
   if m.is_dir():req(safe(m.filename.rstrip('/')) and m.filename.rstrip('/') in dirs,'unexpected directory');continue
   n=m.filename;req(n not in seen and n in regs.keys()|aliases.keys(),'unexpected archive entry');seen.add(n)
   typ=(m.external_attr>>16)&0o170000
   if n in aliases:
    req(typ==0o120000,'alias not symlink in upstream');link=z.read(m).decode('utf-8')
    req(not link.startswith('/') and '\\' not in link,'upstream alias escape')
    target=posixpath.normpath(posixpath.join(posixpath.dirname(n),link));req(safe(target),'upstream alias traversal')
    raw_alias[n]=target;continue
   b,h,x,o,c,d=regs[n];req(typ in (0,0o100000) and m.file_size==b and m.compress_size==c and bool((m.external_attr>>16)&0o111)==bool(x) and m.compress_type==(8 if d else 0),'member metadata mismatch')
   raw.seek(m.header_offset);header=struct.unpack('<IHHHHHIIIHH',raw.read(30));req(header[0]==0x04034b50 and m.header_offset+30+header[-2]+header[-1]==o,'fixed ZIP range mismatch')
   with z.open(m) as f:write(root,n,f,(b,h,x))
 req(seen==regs.keys()|aliases.keys(),'missing pins')
 for n,(b,h,x,src) in aliases.items():
  t=raw_alias[n];visited={n}
  while t in raw_alias:req(t not in visited,'alias cycle');visited.add(t);t=raw_alias[t]
  req(t==src,'reviewed alias target mismatch')
  with (root/src).open('rb') as f:write(root,n,f,(b,h,x))
 return {n:p[:3] for n,p in regs.items()}|{n:p[:3] for n,p in aliases.items()}
def verify_tree(root,pins):
 actual={}
 for p in root.rglob('*'):
  req(not p.is_symlink(),'unexpected stage symlink')
  if p.is_file():actual[p.relative_to(root).as_posix()]=(*file_digest(p),int(bool(p.stat().st_mode&0o111)))
 req(actual==pins,'immutable package changed')
def check_macho(path,cpu):
 with path.open('rb') as f:h=f.read(8)
 req(h[:4] in (bytes.fromhex('cffaedfe'),bytes.fromhex('feedfacf')),'expected thin Mach-O')
 req(int.from_bytes(h[4:8],'little' if h[:4]==bytes.fromhex('cffaedfe') else 'big')==cpu,'native Mach-O CPU mismatch')
 subprocess.run(['/usr/bin/codesign','--verify','--strict',str(path)],check=True,timeout=30)
def snapshot(real,excluded):
 out={};dirs=[real/'Library/Caches',real/'Library/Application Support',real/'Library/Preferences',real/'Library/Logs',real/'.cache',real/'.config',real/'.local/share',real]
 for k in ['DARWIN_USER_CACHE_DIR','DARWIN_USER_TEMP_DIR']:
  p=subprocess.run(['/usr/bin/getconf',k],capture_output=True,text=True,timeout=10)
  if p.returncode==0:dirs.append(P(p.stdout.strip()))
 for d in dirs:
  if not d.is_dir():continue
  for p in d.iterdir():
   if p.resolve().is_relative_to(excluded) or p.is_symlink() or not any(k in p.name.lower() for k in ['jetbrains','kotlin','java','intellij','idea']):continue
   for q in [p,*p.rglob('*')] if p.is_dir() else [p]:
    try:
     if q.resolve().is_relative_to(excluded):continue
     s=q.lstat();out[str(q)]=(s.st_mode,s.st_size,s.st_mtime_ns)
    except OSError:pass
 return out
def smoke(tool,state,work,cpu):
 for n in ['cache','config','data','tmp']:(state/n).mkdir(mode=0o700)
 jbr=tool/'jbr/Contents/Home';exe=tool/'bin/intellij-server';opts=tool/'bin/intellij-server.vmoptions'
 for path in (exe,jbr/'bin/java',jbr/'lib/server/libjvm.dylib'):check_macho(path,cpu)
 real=P.home();excluded=state.parent.resolve();before=snapshot(real,excluded)
 f=work/'Greeting.kt';f.write_text('class Greeting {\n    fun message(): String = "RustCode"\n}\n')
 req(not any(c in str(state) for c in ('"',"'",'\\','\n','\r')),'unsafe JVM path')
 env={'HOME':str(state),'PATH':'/usr/bin:/bin','LANG':'en_US.UTF-8','XDG_CACHE_HOME':str(state/'cache'),'XDG_CONFIG_HOME':str(state/'config'),'XDG_DATA_HOME':str(state/'data'),'TMPDIR':str(state/'tmp'),'_JDK':str(jbr),'JDK_HOME':str(jbr),'JAVA_HOME':str(jbr),'_VM_OPTIONS':str(opts),'IJ_JAVA_OPTIONS':f'-Duser.home="{state}" -Djava.io.tmpdir="{state/"tmp"}"'}
 q=queue.Queue();folders=[{'uri':work.as_uri(),'name':'fixture'}]
 def group(pid):
  return [l for l in subprocess.check_output(['/bin/ps','-axo','pid=,pgid=,stat='],text=True).splitlines() if len(l.split())>=3 and l.split()[1]==str(pid) and not l.split()[2].startswith('Z')]
 def stage_processes():
  return [l for l in subprocess.check_output(['/bin/ps','-axo','pid=,command='],text=True).splitlines() if str(tool) in l and l.strip().split()[0]!=str(os.getpid())]
 with (state/'lsp.stderr').open('wb') as err:
  p=subprocess.Popen([str(exe),'--stdio'],cwd=work,env=env,stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=err,start_new_session=True)
  def reader():
   try:
    while (line:=p.stdout.readline()):
     if not line.lower().startswith(b'content-length:'):continue
     n=int(line.split(b':')[1]);req(0<n<=16*1024*1024,'LSP oversized')
     while p.stdout.readline() not in (b'\r\n',b'\n',b''):pass
     q.put(json.loads(p.stdout.read(n)))
   except Exception as e:q.put({'read_error':repr(e)})
  threading.Thread(target=reader,daemon=True).start()
  def send(x):
   b=json.dumps({'jsonrpc':'2.0'}|x).encode();p.stdin.write(b'Content-Length: '+str(len(b)).encode()+b'\r\n\r\n'+b);p.stdin.flush()
  def response(want,timeout=60):
   end=time.monotonic()+timeout
   while time.monotonic()<end:
    try:m=q.get(timeout=.5)
    except queue.Empty:req(p.poll() is None,'LSP exited');continue
    req('read_error' not in m,'LSP reader error')
    if m.get('id')==want and 'method' not in m:return m
    if 'id' in m and 'method' in m:
     method=m['method'];result=[None]*len(m.get('params',{}).get('items',[])) if method=='workspace/configuration' else (folders if method=='workspace/workspaceFolders' else None)
     send({'id':m['id'],'result':result})
   raise TimeoutError('LSP response '+str(want))
  try:
   start=time.monotonic();send({'id':1,'method':'initialize','params':{'processId':os.getpid(),'rootUri':work.as_uri(),'capabilities':{'textDocument':{'documentSymbol':{'hierarchicalDocumentSymbolSupport':True}}},'workspaceFolders':folders}})
   r=response(1);cap=len(r.get('result',{}).get('capabilities',{}));req(cap>0,'initialize failed');elapsed=round(time.monotonic()-start,3)
   send({'method':'initialized','params':{}});send({'method':'textDocument/didOpen','params':{'textDocument':{'uri':f.as_uri(),'languageId':'kotlin','version':1,'text':f.read_text()}}})
   symbols=None
   for i in range(2,7):
    send({'id':i,'method':'textDocument/documentSymbol','params':{'textDocument':{'uri':f.as_uri()}}})
    r=response(i,25);result=r.get('result')
    if result and 'Greeting' in json.dumps(result) and 'message' in json.dumps(result):symbols=result;break
    time.sleep(.5)
   req(symbols is not None,'missing actual Kotlin document symbols')
   send({'id':7,'method':'shutdown','params':None});req(response(7,20).get('result') is None,'shutdown failed');send({'method':'exit'});p.stdin.close();p.wait(timeout=20)
   req(p.returncode==0 and not group(p.pid) and not stage_processes(),'remaining processes or exit failure')
  finally:
   if p.poll() is None:os.killpg(p.pid,signal.SIGTERM);p.wait(timeout=10)
 time.sleep(1);req(snapshot(real,excluded)==before,'provider-specific real-home state changed')
 return {'init_capabilities':cap,'init_seconds':elapsed,'document_symbols':['Greeting','message'],'exit_code':0,'remaining_processes':0,'real_home_changes':0}
def ci_context(review):
 keys={'ci_repository':'GITHUB_REPOSITORY','ci_sha':'GITHUB_SHA','ci_run_id':'GITHUB_RUN_ID','ci_run_attempt':'GITHUB_RUN_ATTEMPT'}
 if review:return {k:None for k in keys}
 d={k:os.environ.get(v) for k,v in keys.items()}
 req(d['ci_repository']=='nmk-3/RustCode' and re.fullmatch(r'[0-9a-f]{40,64}',d['ci_sha'] or '') and (d['ci_run_id'] or '').isdigit() and (d['ci_run_attempt'] or '').isdigit(),'missing same-repository CI context')
 return d
def main():
 a=argparse.ArgumentParser();a.add_argument('--target',required=True,choices=TARGETS);a.add_argument('--archive',required=True,type=P);a.add_argument('--pins',required=True,type=P);a.add_argument('--aliases',required=True,type=P);a.add_argument('--proof',required=True,type=P);a.add_argument('--tag');a.add_argument('--review-only',action='store_true');args=a.parse_args()
 expected=TARGETS[args.target];machine,triple,cpu,url,bytes_,sha,*_=expected
 req(os.uname().sysname=='Darwin' and os.uname().machine==machine and sysctl('sysctl.proc_translated')!='1','correct native Mac architecture required')
 if machine=='x86_64':req(sysctl('hw.optional.arm64')!='1','Rosetta cannot prove native Intel')
 if args.review_only:req(args.tag is None,'local review cannot claim tag')
 else:req(os.environ.get('GITHUB_ACTIONS')=='true' and os.environ.get('GITHUB_REF_TYPE')=='tag' and os.environ.get('GITHUB_REF_NAME')==args.tag and args.tag and re.fullmatch(r'v\d+\.\d+\.\d+',args.tag) and tuple(map(int,args.tag[1:].split('.')))>(1,0,1),'same future native CI tag required')
 context=ci_context(args.review_only)
 with tempfile.TemporaryDirectory(prefix='rustcode kotlin native proof ') as d:
  root=P(d).resolve();stage=root/'stage';state=root/'private home spaces';work=root/'private fixture'
  for p in (stage,state,work):p.mkdir(mode=0o700)
  pins=extract(args.archive,args.pins,args.aliases,stage,expected)
  proof=smoke(stage/('kotlin-server-'+VERSION),state,work,cpu);verify_tree(stage,pins)
 receipt={'schema':1,'target':args.target,'target_triple':triple,'version':VERSION,'release_eligible':not args.review_only,'tag':args.tag,'official_url':url,'archive_bytes':bytes_,'archive_sha256':sha,'pins_sha256':file_digest(args.pins)[1],'aliases_sha256':file_digest(args.aliases)[1],'native_machine':machine,'mach_o_cpu_type':cpu,'files':len(pins),'proof':proof}|context
 with args.proof.open('x') as f:json.dump(receipt,f,indent=2);f.write('\n')
 print(json.dumps(receipt,indent=2))
if __name__=='__main__':main()
