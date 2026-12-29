#!/usr/bin/env python3
"""Native hosted-Windows actual Ruby LSP protocol gate, no global installation."""
import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import queue
import subprocess
import tarfile
import threading
import time
from build_ruby_companion import get, HOSTS, PACK
LOCAL={'Gemfile': "source 'https://rubygems.org'\ngem 'ruby-lsp', '= 0.26.11'\ngem 'language_server-protocol', '= 3.17.0.6'\ngem 'prism', '= 1.5.3'\ngem 'rbs', '= 3.8.0'\ngem 'logger', '= 1.6.4'\n", 'Gemfile.lock': 'GEM\n  remote: https://rubygems.org/\n  specs:\n    language_server-protocol (3.17.0.6)\n    logger (1.6.4)\n    prism (1.5.3)\n    rbs (3.8.0)\n      logger\n    ruby-lsp (0.26.11)\n      language_server-protocol (~> 3.17.0)\n      prism (>= 1.2, < 2.0)\n      rbs (>= 3, < 5)\n\nPLATFORMS\n  ruby\n\nDEPENDENCIES\n  language_server-protocol (= 3.17.0.6)\n  logger (= 1.6.4)\n  prism (= 1.5.3)\n  rbs (= 3.8.0)\n  ruby-lsp (= 0.26.11)\n\nBUNDLED WITH\n   2.6.9\n', 'specifications/language_server-protocol-3.17.0.6.gemspec': "Gem::Specification.new do |s|\n  s.name = 'language_server-protocol'\n  s.version = '3.17.0.6'\n  s.authors = ['ruby-lsp contributors']\n  s.summary = 'Language Server Protocol data types'\n  s.license = 'MIT'\n  s.require_paths = ['lib']\n  s.required_ruby_version = '>= 2.5.0'\nend\n", 'specifications/ruby-lsp-0.26.11.gemspec': "Gem::Specification.new do |s|\n  s.name = 'ruby-lsp'\n  s.version = '0.26.11'\n  s.authors = ['Shopify']\n  s.summary = 'Ruby language server'\n  s.license = 'MIT'\n  s.homepage = 'https://github.com/Shopify/ruby-lsp'\n  s.require_paths = ['lib']\n  s.bindir = 'exe'\n  s.executables = ['ruby-lsp']\n  s.required_ruby_version = '>= 3.0'\n  s.add_runtime_dependency 'language_server-protocol', '~> 3.17.0'\n  s.add_runtime_dependency 'prism', '>= 1.2', '< 2.0'\n  s.add_runtime_dependency 'rbs', '>= 3', '< 5'\nend\n"}
HOSTS.add("rubygems.org")
GEMS=[
 ("ruby-lsp-0.26.11",151552,"4cc8f1587237ff8c9031680b5491df901a82559eeaa1ae96863ffe700b32583d",2560,146506),
 ("language_server-protocol-3.17.0.6",121856,"5ef2c0c138f8267e1bc631d3328347d354f96724b0af22f2c79516120443b7f0",5632,113958),
]
FIXTURE_SHA="2513937e657866521b7ad6d5a8bb3dcbc6154431e19d881cd34b2168a8109ef8"
def sha(data):return hashlib.sha256(data).hexdigest()
def prepare(directory,cache=None):
 manifest=PACK/'ruby-lsp-frozen-fixture.json'
 if sha(manifest.read_bytes())!=FIXTURE_SHA:raise ValueError("Frozen fixture manifest mismatch")
 entries=json.loads(manifest.read_text())['files'];assert len(entries)==486
 root=directory/'frozen-gems';root.mkdir()
 gem_data={}
 for name,n,h,off,length in GEMS:
  pin={"url":"https://rubygems.org/gems/"+name+".gem","bytes":n,"sha256":h}
  f=directory/(name+'.gem')
  get(pin,f,cache/f.name if cache else None)
  b=f.read_bytes()
  gem_data[name]=tarfile.open(fileobj=io.BytesIO(b[off:off+length]),mode="r:gz")
 try:
  for e in entries:
   name=e['relative']
   assert all(x not in ('','.','..') for x in name.split('/')) and '\\' not in name and ':' not in name
   if name in LOCAL:b=LOCAL[name].encode('utf-8')
   else:
    parts=name.split('/',2);assert parts[0]=='gems';t=gem_data[parts[1]]
    member=t.getmember(parts[2]);assert member.isfile()
    b=t.extractfile(member).read()
   assert len(b)==e['bytes'] and sha(b)==e['sha256']
   dst=root/name;dst.parent.mkdir(parents=True,exist_ok=True)
   with dst.open('xb') as f:f.write(b)
 finally:
  for t in gem_data.values():t.close()
 return root,{e['relative']:e['sha256'] for e in entries}

class WindowsJob:
 """Own the native LSP process tree; closing the job kills descendants."""
 def __init__(self,process):
  import ctypes as c
  from ctypes import wintypes as w
  U64=c.c_uint64; SZ=c.c_size_t; DWORD=w.DWORD
  class BasicLimit(c.Structure):
   _fields_=[("PerProcessUserTimeLimit",c.c_int64),("PerJobUserTimeLimit",c.c_int64),("LimitFlags",DWORD),("MinimumWorkingSetSize",SZ),("MaximumWorkingSetSize",SZ),("ActiveProcessLimit",DWORD),("Affinity",SZ),("PriorityClass",DWORD),("SchedulingClass",DWORD)]
  class IoCounters(c.Structure):
   _fields_=[(n,U64) for n in ("ReadOperationCount","WriteOperationCount","OtherOperationCount","ReadTransferCount","WriteTransferCount","OtherTransferCount")]
  class ExtendedLimit(c.Structure):
   _fields_=[("BasicLimitInformation",BasicLimit),("IoInfo",IoCounters),("ProcessMemoryLimit",SZ),("JobMemoryLimit",SZ),("PeakProcessMemoryUsed",SZ),("PeakJobMemoryUsed",SZ)]
  class Accounting(c.Structure):
   _fields_=[(n,c.c_int64) for n in ("TotalUserTime","TotalKernelTime","ThisPeriodTotalUserTime","ThisPeriodTotalKernelTime")]+[(n,DWORD) for n in ("TotalPageFaultCount","TotalProcesses","ActiveProcesses","TotalTerminatedProcesses")]
  k=c.WinDLL("kernel32",use_last_error=True)
  k.CreateJobObjectW.argtypes=[c.c_void_p,w.LPCWSTR];k.CreateJobObjectW.restype=w.HANDLE
  k.SetInformationJobObject.argtypes=[w.HANDLE,c.c_int,c.c_void_p,DWORD];k.SetInformationJobObject.restype=w.BOOL
  k.AssignProcessToJobObject.argtypes=[w.HANDLE,w.HANDLE];k.AssignProcessToJobObject.restype=w.BOOL
  k.QueryInformationJobObject.argtypes=[w.HANDLE,c.c_int,c.c_void_p,DWORD,c.c_void_p];k.QueryInformationJobObject.restype=w.BOOL
  k.CloseHandle.argtypes=[w.HANDLE];k.CloseHandle.restype=w.BOOL
  self.k=k;self.c=c;self.Accounting=Accounting
  self.handle=k.CreateJobObjectW(None,None)
  if not self.handle:raise c.WinError(c.get_last_error())
  lim=ExtendedLimit();lim.BasicLimitInformation.LimitFlags=0x2000
  if not k.SetInformationJobObject(self.handle,9,c.byref(lim),c.sizeof(lim)) or not k.AssignProcessToJobObject(self.handle,w.HANDLE(int(process._handle))):
   error=c.get_last_error();self.close();raise c.WinError(error)
 def active(self):
  a=self.Accounting()
  if not self.k.QueryInformationJobObject(self.handle,1,self.c.byref(a),self.c.sizeof(a),None):raise self.c.WinError(self.c.get_last_error())
  return a.ActiveProcesses
 def close(self):
  if self.handle:self.k.CloseHandle(self.handle);self.handle=None

def run(directory,gems,expected):
 if os.name!='nt':raise SystemExit('Native Windows runner required')
 root=(directory/'moved Ruby runtime').resolve()
 exe=root/'bin/ruby.exe';assert exe.is_file()
 home=directory/'lsp-private-home';home.mkdir()
 workspace=directory/'lsp-workspace';workspace.mkdir()
 src=workspace/'greeter.rb'
 body='class Greeter\n  def hello(name)\n    "Hello #{name}"\n  end\nend\n\nGreeter.new.hello("RustCode")\n'
 src.write_text(body,encoding='utf-8')
 marker=workspace/'gemfile-was-evaluated'
 (workspace/'Gemfile').write_text("File.write("+repr(marker.as_posix())+", 'bad'); raise 'workspace Gemfile evaluated'\n",encoding='utf-8')
 sysroot=Path(os.environ['SystemRoot']).resolve()
 env={'PATH':str(root/'bin')+os.pathsep+str(sysroot/'System32'),'SystemRoot':str(sysroot),'WINDIR':str(sysroot),
      'HOME':str(home),'USERPROFILE':str(home),'APPDATA':str(home),'LOCALAPPDATA':str(home),'TEMP':str(home),'TMP':str(home),'NoDefaultCurrentDirectoryInExePath':'1','OPENSSL_CONF':'NUL','OPENSSL_MODULES':str(root/'lib/ruby/3.4.0/lib/ossl-modules'),'SSL_CERT_FILE':str(root/'lib/ruby/3.4.0/etc/ssl/cert.pem'),
      'GEM_HOME':str(gems),'GEM_PATH':os.pathsep.join([str(gems),str(root/'lib/ruby/gems/3.4.0')]),
      'BUNDLE_GEMFILE':str(gems/'Gemfile'),'BUNDLE_FROZEN':'true','BUNDLE_IGNORE_CONFIG':'true','BUNDLE_DISABLE_VERSION_CHECK':'true'}
 boot="prefix=File.realpath(ARGV.shift); $LOAD_PATH.replace([prefix+'/lib/ruby/3.4.0',prefix+'/lib/ruby/3.4.0/x64-mingw-ucrt']); require 'rubygems'; require 'bundler/setup'; $0=ARGV.shift; load $0"
 cmd=[str(exe),'--disable-gems','-I',str(root/'lib/ruby/3.4.0'),'-I',str(root/'lib/ruby/3.4.0/x64-mingw-ucrt'),'-E','UTF-8','-e',boot,'--',root.as_posix(),str(gems/'gems/ruby-lsp-0.26.11/exe/ruby-lsp')]
 with (directory/'ruby-lsp-stderr.log').open('wb') as err:
  p=subprocess.Popen(cmd,cwd=workspace,env=env,stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=err,creationflags=subprocess.CREATE_NO_WINDOW)
  try:job=WindowsJob(p)
  except Exception:
   if p.poll() is None:p.kill();p.wait(timeout=5)
   raise
  q=queue.Queue()
  def read():
   try:
    while True:
     n=None
     while True:
      line=p.stdout.readline(8193)
      if not line:return
      assert len(line)<=8192
      if not line.strip():break
      if line.lower().startswith(b'content-length:'):n=int(line.split(b':',1)[1])
     assert n and n<=4*1024*1024
     b=p.stdout.read(n);assert len(b)==n;q.put(json.loads(b))
   except Exception as e:q.put(e)
   finally:q.put(None)
  threading.Thread(target=read,daemon=True).start()
  def send(m):
   data=json.dumps({'jsonrpc':'2.0',**m}).encode('utf-8');p.stdin.write(b'Content-Length: '+str(len(data)).encode()+b'\r\n\r\n'+data);p.stdin.flush()
  def ask(i,method,params):
   send({'id':i,'method':method,'params':params});deadline=time.monotonic()+20
   while time.monotonic()<deadline:
    m=q.get(timeout=max(.1,deadline-time.monotonic()))
    if m is None:raise RuntimeError('Server closed early')
    if isinstance(m,Exception):raise m
    if 'id' in m and 'method' in m:
     result=[] if m['method']=='workspace/configuration' else None
     if m['method']=='workspace/workspaceFolders':result=[{'uri':workspace.as_uri(),'name':'fixture'}]
     if m['method']=='workspace/applyEdit':result={'applied':False}
     send({'id':m['id'],'result':result})
    elif m.get('id')==i:
     assert 'error' not in m,m;return m.get('result')
   raise TimeoutError(method)
  try:
   init=ask(1,'initialize',{'processId':os.getpid(),'rootUri':workspace.as_uri(),'workspaceFolders':[{'uri':workspace.as_uri(),'name':'fixture'}],'capabilities':{'general':{'positionEncodings':['utf-16']},'workspace':{'configuration':True,'workspaceFolders':True},'textDocument':{'documentSymbol':{'hierarchicalDocumentSymbolSupport':True}}},'initializationOptions':{'formatter':'none','linters':[]}})
   assert init['capabilities']['documentSymbolProvider']
   send({'method':'initialized','params':{}})
   send({'method':'textDocument/didOpen','params':{'textDocument':{'uri':src.as_uri(),'languageId':'ruby','version':1,'text':body}}})
   symbols=ask(2,'textDocument/documentSymbol',{'textDocument':{'uri':src.as_uri()}})
   assert any(x.get('name')=='Greeter' for x in symbols),symbols
   ask(3,'shutdown',None);send({'method':'exit','params':None});p.wait(timeout=10);assert p.returncode==0
   deadline=time.monotonic()+3
   while job.active() and time.monotonic()<deadline:time.sleep(.05)
   assert job.active()==0, 'Ruby LSP left a child process'
  finally:
   job.close()
   if p.poll() is None:p.wait(timeout=5)
 assert not marker.exists() and not (workspace/'.ruby-lsp').exists()
 after={f.relative_to(gems).as_posix():sha(f.read_bytes()) for f in gems.rglob('*') if f.is_file()}
 assert after==expected
 runtime_pins=json.loads((directory/'manifest.json').read_text())['files']
 runtime_after={}
 for f in root.rglob('*'):
  assert not f.is_symlink()
  if f.is_file():runtime_after[f.relative_to(root).as_posix()]=sha(f.read_bytes())
 assert runtime_after=={x['relative']:x['sha256'] for x in runtime_pins}
 with (directory/'ruby-windows-lsp-pass.txt').open('xb') as f:f.write(b'native-lsp-init-documentSymbol-shutdown-exit0-job-empty-exact-trees-no-project-gemfile-pass\n')
 print('Native Ruby LSP initialize / documentSymbol / shutdown PASS, no global gem or project Gemfile')

def main():
 p=argparse.ArgumentParser();p.add_argument('directory',type=Path);p.add_argument('--prepare-only',action='store_true');p.add_argument('--review-cache',type=Path);a=p.parse_args()
 directory=a.directory.resolve();gems,expected=prepare(directory,a.review_cache)
 if a.prepare_only:print('Frozen fixture preparation PASS');return
 run(directory,gems,expected)
if __name__=='__main__':main()
