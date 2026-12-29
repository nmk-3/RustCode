#!/usr/bin/env python3
"""Exact Kotlin native review. GitHub-hosted Windows x64 only; no developer host.

The release receipt is a build input, not a cryptographic attestation. Only
the same trusted release job sets the build gate after this script succeeds.
"""
import argparse
import ctypes as c
import ctypes.wintypes as w
import hashlib
import json
import os
from pathlib import Path
import queue
import re
import shutil
import struct
import subprocess
import threading
import time
import urllib.request
import zipfile

URL = "https://download.jetbrains.com/language-server/kotlin-server/271.6135.0/kotlin-server-271.6135.0.win.zip"
ARCHIVE_BYTES = 373689667
ARCHIVE_SHA = "2f64aa45b87fc5defde63ca67c1bd63eda582a4b2c352f39901201ebc6316e0f"
PIN_SHA = "dfae564787a555c1f7c353570a001385d794684b111dad83529354869e99ea35"
PIN_BYTES = 156226
EXPANDED = 1208076889
REPO = Path(__file__).resolve().parents[2]
PINS = REPO / "editor/src/lsp/jvm_pins/kotlin-win.tsv"
SOURCE = "fun double(value: Int): Int = value * 2\nfun main() {\n    val result = double(21)\n    println(result)\n}\n"


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def log(*args):
    print(*args, flush=True)


def parse_pins():
    require(PINS.stat().st_size == PIN_BYTES and digest(PINS) == PIN_SHA, "wrong pinned Windows manifest")
    pins = {}
    folded = set()
    for row in PINS.read_text(encoding="utf-8").splitlines():
        name, n, sha, executable, offset, packed, deflate = row.split("\t")
        parts = name.split("/")
        require(all(p not in ("", ".", "..") and not re.search(r'[\\:<>"|?*\x00-\x1f]', p)
                    and not p.endswith((".", " "))
                    and not re.match(r"(?i)^(con|prn|aux|nul|com[1-9]|lpt[1-9])(?:\.|$)", p)
                    for p in parts), "unsafe pin name")
        n, offset, packed = map(int, (n, offset, packed))
        require(name.casefold() not in folded and re.fullmatch("[0-9a-f]{64}", sha)
                and executable in ("0", "1") and deflate in ("0", "1")
                and 0 <= n <= EXPANDED and 0 <= offset <= ARCHIVE_BYTES
                and 0 <= packed <= ARCHIVE_BYTES - offset, "bad pin")
        folded.add(name.casefold())
        pins[name] = (n, sha, offset, packed, int(deflate))
    require(len(pins) == 1168 and sum(p[0] for p in pins.values()) == EXPANDED, "wrong pin count/size")
    return pins


class Redirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        from urllib.parse import urlparse
        u = urlparse(newurl)
        require(u.scheme == "https" and u.hostname in ("download.jetbrains.com", "download-cdn.jetbrains.com")
                and u.port in (None, 443) and not u.username and not u.password, "unexpected download redirect")
        return super().redirect_request(req, fp, code, msg, headers, newurl)


def fetch(path):
    start = time.monotonic()
    n = 0
    sha = hashlib.sha256()
    opener = urllib.request.build_opener(Redirect())
    with opener.open(URL, timeout=40) as r, path.open("xb") as f:
        require(r.headers.get("Content-Length") in (None, str(ARCHIVE_BYTES)), "wrong archive length")
        while True:
            require(time.monotonic() - start < 600, "download timeout")
            b = r.read(1024 * 1024)
            if not b:
                break
            n += len(b)
            require(n <= ARCHIVE_BYTES, "oversized archive")
            sha.update(b)
            f.write(b)
    require(n == ARCHIVE_BYTES and sha.hexdigest() == ARCHIVE_SHA, "archive integrity mismatch")
    log("Kotlin official archive verified", n, sha.hexdigest())


def extract(archive, dest, pins):
    require(archive.stat().st_size == ARCHIVE_BYTES and digest(archive) == ARCHIVE_SHA, "archive mismatch")
    dest.mkdir()
    seen = set()
    dirs = {"/".join(parts[:i]) for name in pins for parts in [name.split("/")] for i in range(1, len(parts))}
    with zipfile.ZipFile(archive) as z, archive.open("rb") as raw:
        for i in z.infolist():
            name = i.filename.rstrip("/")
            require(not ((i.external_attr >> 16) & 0o170000) == 0o120000, "archive symlink")
            if i.is_dir():
                require(name in dirs, "unexpected archive directory")
                continue
            require(name in pins and name not in seen, "unexpected or duplicate archive member")
            seen.add(name)
            n, sha, offset, packed, deflate = pins[name]
            raw.seek(i.header_offset)
            local = raw.read(30)
            require(len(local) == 30 and local[:4] == b"PK\x03\x04", "invalid local ZIP header")
            fnlen, xlen = struct.unpack_from("<HH", local, 26)
            require(i.file_size == n and i.compress_size == packed
                    and i.header_offset + 30 + fnlen + xlen == offset
                    and i.compress_type == (zipfile.ZIP_DEFLATED if deflate else zipfile.ZIP_STORED),
                    "archive range differs from production manifest")
            destfile = dest.joinpath(*name.split("/"))
            destfile.parent.mkdir(parents=True, exist_ok=True)
            with z.open(i) as src, destfile.open("xb") as out:
                dh = hashlib.sha256()
                size = 0
                while b := src.read(1024 * 1024):
                    size += len(b)
                    require(size <= n, "expanded member size exceeded")
                    dh.update(b)
                    out.write(b)
            require((size, dh.hexdigest()) == (n, sha), "pinned member mismatch")
    require(seen == pins.keys(), "missing archive members")
    verify(dest, pins)


def walk_plain(root):
    require(not root.is_symlink() and not root.is_junction(), "unexpected reparse point")
    for child in root.iterdir():
        require(not child.is_symlink() and not child.is_junction(), "unexpected reparse point")
        yield child
        if child.is_dir():
            yield from walk_plain(child)


def verify(dest, pins):
    actual = {}
    actual_dirs = set()
    expected_dirs = {"/".join(parts[:i]) for name in pins for parts in [name.split("/")] for i in range(1, len(parts))}
    for p in walk_plain(dest):
        name = p.relative_to(dest).as_posix()
        if p.is_file():
            actual[name] = (p.stat().st_size, digest(p))
        else:
            require(p.is_dir(), "unexpected nonregular member")
            actual_dirs.add(name)
    require(actual == {name: pin[:2] for name, pin in pins.items()} and actual_dirs == expected_dirs,
            "pinned tree modified")
    log("verified exact package tree", len(actual), EXPANDED)


def hosted():
    require(hasattr(Path, "is_junction"), "Python 3.12+ required")
    require(os.name == "nt" and os.environ.get("GITHUB_ACTIONS") == "true"
            and os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted"
            and os.environ.get("RUNNER_OS") == "Windows" and os.environ.get("RUNNER_ARCH") == "X64",
            "Native execution is only permitted on a GitHub-hosted Windows x64 runner")


def private_environment(package, state):
    k = c.WinDLL("kernel32", use_last_error=True)
    buf = c.create_unicode_buffer(32768)
    length = k.GetSystemDirectoryW(buf, len(buf))
    require(0 < length < len(buf), "cannot resolve native system directory")
    system = Path(buf.value)
    require(system.is_absolute() and system.name.lower() == "system32" and system.is_dir(), "invalid system directory")
    state.mkdir()
    for n in ("cache", "config", "data", "tmp", "appdata", "localappdata"):
        (state / n).mkdir()
    require(state.drive and not state.drive.startswith("\\") and not re.search(r'["\'\x00-\x1f]', str(state)), "unsafe private path")
    jbr = package / "jbr"
    tmp = state / "tmp"
    return {
        "PATH": str(system), "SystemRoot": str(system.parent), "WINDIR": str(system.parent),
        "NoDefaultCurrentDirectoryInExePath": "1",
        "_JDK": str(jbr), "JDK_HOME": str(jbr), "JAVA_HOME": str(jbr),
        "_VM_OPTIONS": str(package / "bin/intellij-server.exe.vmoptions"),
        "HOME": str(state), "USERPROFILE": str(state), "HOMEDRIVE": state.drive,
        "HOMEPATH": str(state)[len(state.drive):], "APPDATA": str(state / "appdata"),
        "LOCALAPPDATA": str(state / "localappdata"),
        "XDG_CACHE_HOME": str(state / "cache"), "XDG_CONFIG_HOME": str(state / "config"),
        "XDG_DATA_HOME": str(state / "data"), "TEMP": str(tmp), "TMP": str(tmp), "TMPDIR": str(tmp),
        "IJ_JAVA_OPTIONS": f'-Duser.home="{state.as_posix()}" -Djava.io.tmpdir="{tmp.as_posix()}"',
    }


def profile_snapshot():
    # Detect persistent writes in relevant real profile locations and Java/JetBrains
    # registry subtrees. This is evidence about these locations, not a sandbox.
    import winreg
    values = {}
    def walk(keyname):
        try:
            with winreg.OpenKey(winreg.HKEY_CURRENT_USER, keyname, 0, winreg.KEY_READ) as key:
                nk, nv, modified = winreg.QueryInfoKey(key)
                values[keyname] = (nk, nv, modified, tuple(repr(winreg.EnumValue(key, i)) for i in range(nv)))
                for i in range(nk):
                    walk(keyname + "\\" + winreg.EnumKey(key, i))
        except FileNotFoundError:
            pass
    for key in (r"Software\JavaSoft\Prefs", r"Software\JetBrains", r"Software\Kotlin"):
        walk(key)
    paths = {}
    for env in ("APPDATA", "LOCALAPPDATA", "USERPROFILE"):
        base = Path(os.environ[env])
        names = ("JetBrains", "Kotlin", "kotlin-language-server") if env != "USERPROFILE" else (
            ".java", ".kotlin", ".gradle", ".m2", ".cache/JetBrains", ".cache/kotlin",
            ".config/JetBrains", ".config/kotlin", ".local/share/JetBrains", ".local/share/kotlin")
        for name in names:
            p = base / name
            if p.exists():
                require(not p.is_symlink() and not p.is_junction(), "profile snapshot encountered reparse point")
                for child in [p, *(walk_plain(p) if p.is_dir() else ())]:
                    st = child.stat()
                    paths[str(child)] = (st.st_mode, st.st_size, st.st_mtime_ns,
                                         digest(child) if child.is_file() else None)
    return values, paths


def run_native(package, state, work, log_dir):
    # Own parent process joins a non-breakaway job before any server starts.
    # Children inherit the job atomically, and the last handle kills the job
    # on abort, including launcher descendants. The runner itself is outside.
    k=c.WinDLL('kernel32',use_last_error=True)
    k.CreateJobObjectW.restype=w.HANDLE;k.GetCurrentProcess.restype=w.HANDLE
    k.SetInformationJobObject.argtypes=[w.HANDLE,c.c_int,c.c_void_p,w.DWORD]
    k.AssignProcessToJobObject.argtypes=[w.HANDLE,w.HANDLE]
    k.QueryInformationJobObject.argtypes=[w.HANDLE,c.c_int,c.c_void_p,w.DWORD,c.POINTER(w.DWORD)]
    k.CloseHandle.argtypes=[w.HANDLE]
    class BASIC(c.Structure):
        _fields_=[('PerProcessUserTimeLimit',c.c_longlong),('PerJobUserTimeLimit',c.c_longlong),('LimitFlags',w.DWORD),('MinimumWorkingSetSize',c.c_size_t),('MaximumWorkingSetSize',c.c_size_t),('ActiveProcessLimit',w.DWORD),('Affinity',c.c_size_t),('PriorityClass',w.DWORD),('SchedulingClass',w.DWORD)]
    class IO(c.Structure):_fields_=[(x,c.c_ulonglong) for x in ('ReadOperationCount','WriteOperationCount','OtherOperationCount','ReadTransferCount','WriteTransferCount','OtherTransferCount')]
    class EXT(c.Structure):_fields_=[('BasicLimitInformation',BASIC),('IoInfo',IO),('ProcessMemoryLimit',c.c_size_t),('JobMemoryLimit',c.c_size_t),('PeakProcessMemoryUsed',c.c_size_t),('PeakJobMemoryUsed',c.c_size_t)]
    class PIDLIST(c.Structure):_fields_=[('assigned',w.DWORD),('count',w.DWORD),('pids',c.c_size_t*256)]
    job=k.CreateJobObjectW(None,None);assert job
    limits=EXT();limits.BasicLimitInformation.LimitFlags=0x2000
    assert k.SetInformationJobObject(job,9,c.byref(limits),c.sizeof(limits)),c.get_last_error()
    assert k.AssignProcessToJobObject(job,k.GetCurrentProcess()),('job assign',c.get_last_error())
    def jobpids():
        x=PIDLIST(); assert k.QueryInformationJobObject(job,3,c.byref(x),c.sizeof(x),None),c.get_last_error()
        return list(x.pids[:x.count])


    env = private_environment(package, state)
    work.mkdir()
    source = work / "Main.kt"
    source.write_text(SOURCE, encoding="utf-8", newline="\n")
    source_sha = digest(source)
    uri = source.as_uri()
    inbox = queue.Queue(maxsize=1024)
    received = []
    err_path = log_dir / "server.stderr"
    server = None
    try:
        with err_path.open("xb") as err:
            server = subprocess.Popen([str(package / "bin/intellij-server.exe"), "--stdio"],
                                      env=env, cwd=work, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                      stderr=err, creationflags=subprocess.CREATE_NO_WINDOW)
            require(server.pid in jobpids(), "server escaped owned Windows Job")
            def reader():
                try:
                    while True:
                        header = {}
                        while True:
                            line = server.stdout.readline(8192)
                            if not line:
                                return
                            require(len(line) < 8192, "oversized LSP header")
                            if line in (b"\r\n", b"\n"):
                                break
                            key, value = line.split(b":", 1)
                            header[key.strip().lower()] = value.strip()
                        n = int(header[b"content-length"])
                        require(0 < n <= 16 * 1024**2, "oversized LSP frame")
                        data = server.stdout.read(n)
                        require(len(data) == n, "truncated LSP frame")
                        inbox.put(json.loads(data), timeout=5)
                except Exception as error:
                    inbox.put({"reader_error": repr(error)}, timeout=5)
            threading.Thread(target=reader, daemon=True).start()
            def send(method=None, params=None, request_id=None, result=None):
                message = {"jsonrpc": "2.0"}
                if method is not None:
                    message.update(method=method, params=params)
                else:
                    message["result"] = result
                if request_id is not None:
                    message["id"] = request_id
                data = json.dumps(message, separators=(",", ":")).encode()
                server.stdin.write(b"Content-Length: " + str(len(data)).encode() + b"\r\n\r\n" + data)
                server.stdin.flush()
            started = time.monotonic()
            folders = [{"uri": work.as_uri(), "name": "fixture"}]
            def response(request_id, seconds):
                until = min(started + 300, time.monotonic() + seconds)
                while time.monotonic() < until:
                    try:
                        msg = inbox.get(timeout=0.5)
                    except queue.Empty:
                        require(server.poll() is None, "server exited early")
                        continue
                    require("reader_error" not in msg, msg)
                    require(len(received) < 2048, "too many protocol messages")
                    received.append(msg)
                    if msg.get("id") == request_id and "method" not in msg:
                        require("error" not in msg, msg)
                        return msg.get("result")
                    if "id" in msg and "method" in msg:
                        method = msg["method"]
                        # All mutations, commands, external URLs and unknown requests
                        # are rejected; no callback is ever executed.
                        if method == "workspace/configuration":
                            result = [None] * len(msg.get("params", {}).get("items", []))
                        elif method == "workspace/workspaceFolders":
                            result = folders
                        elif method == "workspace/applyEdit":
                            result = {"applied": False}
                        else:
                            result = None
                        send(request_id=msg["id"], result=result)
                raise TimeoutError(f"LSP response {request_id} timed out")
            send("initialize", {"processId": os.getpid(), "rootUri": work.as_uri(),
                               "capabilities": {"workspace": {"workspaceFolders": True, "configuration": True},
                                                "textDocument": {"documentSymbol": {"hierarchicalDocumentSymbolSupport": True}}},
                               "workspaceFolders": folders}, 1)
            result = response(1, 120)
            require(isinstance(result, dict) and result.get("capabilities"), "missing initialize capabilities")
            log("Kotlin initialize", round(time.monotonic() - started, 2), "s")
            send("initialized", {})
            send("textDocument/didOpen", {"textDocument": {"uri": uri, "languageId": "kotlin", "version": 1, "text": SOURCE}})
            # Indexing can be asynchronous. Repeat bounded read-only requests until
            # actual symbol names and semantic hover appear; don't accept null.
            symbols = hover = None
            for i in range(10):
                send("textDocument/documentSymbol", {"textDocument": {"uri": uri}}, 10 + i)
                symbols = response(10 + i, 25)
                if isinstance(symbols, list) and {"double", "main"} <= {s.get("name") for s in symbols}:
                    break
                time.sleep(2)
            require(isinstance(symbols, list) and {"double", "main"} <= {s.get("name") for s in symbols},
                    "actual Kotlin document symbols missing")
            for i in range(10):
                send("textDocument/hover", {"textDocument": {"uri": uri}, "position": {"line": 2, "character": 18}}, 30 + i)
                hover = response(30 + i, 25)
                if isinstance(hover, dict) and hover.get("contents"):
                    break
                time.sleep(2)
            require(isinstance(hover, dict) and hover.get("contents"), "actual Kotlin semantic hover missing")
            log("Kotlin documentSymbol and hover PASS")
            send("shutdown", None, 99)
            require(response(99, 30) is None, "invalid shutdown result")
            send("exit")
            server.stdin.close()
            require(server.wait(timeout=30) == 0, "nonzero LSP exit")
        until = time.monotonic() + 15
        while set(jobpids()) != {os.getpid()} and time.monotonic() < until:
            time.sleep(0.25)
        require(set(jobpids()) == {os.getpid()}, "owned child processes remain")
        require(digest(source) == source_sha and list(work.iterdir()) == [source], "workspace mutated")
        require(any(state.glob("tmp/**/intellij-server.log")), "private JVM log missing")
        log("Kotlin clean exit, owned child processes empty, workspace unchanged")
    finally:
        if server is not None and server.poll() is None:
            server.kill()
            server.wait(timeout=10)
        (log_dir / "protocol.json").write_text(json.dumps(received, indent=2), encoding="utf-8")
        # Don't close the Job handle while still in it: on process exit, the OS
        # closes it and atomically terminates any unexpected surviving children.


def main():
    if not __debug__:
        raise RuntimeError("Python optimized mode is not supported")
    parser = argparse.ArgumentParser()
    parser.add_argument("directory", nargs="?", type=Path)
    parser.add_argument("--manifest-only", action="store_true")
    parser.add_argument("--release-tag")
    args = parser.parse_args()
    pins = parse_pins()
    if args.manifest_only:
        require(not args.release_tag, "manifest-only is not a native review")
        log("manifest pins verified", len(pins), PIN_SHA)
        return
    hosted()
    require(args.directory is not None, "fresh directory required")
    temp = Path(os.environ["RUNNER_TEMP"]).resolve()
    root = args.directory.resolve()
    require(root.is_relative_to(temp) and root != temp and not root.exists(), "need fresh private RUNNER_TEMP directory")
    require(shutil.disk_usage(temp).free > 3 * 1024**3, "insufficient review disk space")
    if args.release_tag:
        require(re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", args.release_tag)
                and os.environ.get("GITHUB_REF_TYPE") == "tag"
                and os.environ.get("GITHUB_REF_NAME") == args.release_tag, "release tag mismatch")
    root.mkdir()
    archive = root / "kotlin.zip"
    fetch(archive)
    package = root / "relocated Kotlin server"
    extract(archive, package, pins)
    before = profile_snapshot()
    try:
        run_native(package, root / "Kotlin private state", root / "isolated Kotlin workspace", root)
    finally:
        verify(package, pins)
        require(profile_snapshot() == before, "persistent real-user Java/JetBrains/profile changes detected")
        log("known real-user profile and registry subtrees unchanged")
    if args.release_tag:
        receipt = "\n".join(("rustcode-kotlin-windows-native-v1", args.release_tag, "windows-x86_64-msvc",
                            ARCHIVE_SHA, PIN_SHA, digest(Path(__file__)),
                            os.environ["GITHUB_SHA"], "initialize,symbol,hover,shutdown,private-state,clean-job", ""))
        with (root / "kotlin-native-review.txt").open("x", encoding="ascii", newline="\n") as f:
            f.write(receipt)
    log("Native Windows Kotlin review PASS")


if __name__ == "__main__":
    main()
