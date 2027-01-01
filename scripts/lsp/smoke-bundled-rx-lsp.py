"""Exercise the native packaged GUI executable in its hidden stdio mode.
Requires Python standard library only. Never installs an external server.
"""
import json
import os
from pathlib import Path
import queue
import subprocess
import sys
import tempfile
import threading
import time

REPO = Path(__file__).resolve().parents[2]
SAMPLES = json.loads((REPO / "editor/vendor/rx-lsp/tests/languages.json").read_text(encoding="utf-8"))
MODE = "--rx-lsp"
MAX_HEADER = 8192
MAX_BODY = 32 * 1024 * 1024
FLAGS = subprocess.CREATE_NO_WINDOW if os.name == "nt" else 0
IMAGE_SHARE_WAIT = 4.0
IMAGE_SHARE_INTERVAL = 0.1
ERROR_SHARING_VIOLATION = 32


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def receive(pipe, messages):
    try:
        while True:
            line = pipe.readline(MAX_HEADER + 1)
            if not line:
                messages.put(EOFError("Worker stdout closed"))
                return
            require(len(line) <= MAX_HEADER, "Oversized header")
            require(line.startswith(b"Content-Length: "), f"Non-LSP output: {line[:100]!r}")
            size = int(line[len(b"Content-Length: "):])
            require(0 <= size <= MAX_BODY, "Invalid body length")
            require(pipe.readline(MAX_HEADER + 1) == b"\r\n", "Missing header terminator")
            body = pipe.read(size)
            require(len(body) == size, "Truncated body")
            messages.put(json.loads(body))
    except Exception as exc:
        messages.put(exc)


def visible_windows(pid):
    if os.name != "nt":
        return []
    import ctypes
    from ctypes import wintypes
    user32 = ctypes.WinDLL("user32", use_last_error=True)
    callback_type = ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
    found = []
    user32.GetWindowThreadProcessId.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.DWORD)]
    user32.GetWindowThreadProcessId.restype = wintypes.DWORD
    user32.IsWindowVisible.argtypes = [wintypes.HWND]
    user32.IsWindowVisible.restype = wintypes.BOOL
    user32.EnumWindows.argtypes = [callback_type, wintypes.LPARAM]
    user32.EnumWindows.restype = wintypes.BOOL

    @callback_type
    def visit(hwnd, _):
        owner = wintypes.DWORD()
        user32.GetWindowThreadProcessId(hwnd, ctypes.byref(owner))
        if owner.value == pid and user32.IsWindowVisible(hwnd):
            found.append(int(hwnd))
        return True

    user32.EnumWindows(visit, 0)
    return found


def wait_exclusive_image_open(create, close, last_error, invalid_handle, lane,
                              *, monotonic=time.monotonic, sleep=time.sleep):
    """Require a real exclusive handle; tolerate only a brief sharing violation."""
    start = monotonic()
    deadline = start + IMAGE_SHARE_WAIT
    first_error = None
    while True:
        handle = create()
        if handle not in (None, invalid_handle):
            acquired = monotonic()
            require(close(handle), f"{lane}: Could not close exclusive verification handle")
            if first_error is not None:
                require(acquired < deadline,
                        f"{lane}: exclusive image verification succeeded after its deadline "
                        f"(first Win32 error {first_error}, elapsed {acquired - start:.3f}s)")
                print(f"{lane}: exclusive image verification passed after {acquired - start:.3f}s "
                      f"(first Win32 error {first_error})", flush=True)
            return
        error = last_error()
        if first_error is None:
            first_error = error
            print(f"{lane}: exclusive image verification first Win32 error {first_error} "
                  f"at {monotonic() - start:.3f}s", flush=True)
        # Do not retry access/permission errors or any unobserved failure.
        remaining = deadline - monotonic()
        if error != ERROR_SHARING_VIOLATION or remaining <= 0:
            break
        sleep(min(IMAGE_SHARE_INTERVAL, remaining))
        if monotonic() >= deadline:
            break
    raise RuntimeError(f"{lane}: Worker image still held: Win32 error {error} "
                       f"(first error {first_error}, elapsed {monotonic() - start:.3f}s)")


def verify_exclusive_image_open(exe, lane):
    if os.name != "nt":
        return
    # Ask for an exclusive read/delete-capable handle, without modifying the
    # staged file. A surviving process holding the image must not be ignored.
    import ctypes
    from ctypes import wintypes
    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    kernel.CreateFileW.argtypes = [wintypes.LPCWSTR, wintypes.DWORD, wintypes.DWORD,
                                   ctypes.c_void_p, wintypes.DWORD, wintypes.DWORD, wintypes.HANDLE]
    kernel.CreateFileW.restype = wintypes.HANDLE
    kernel.CloseHandle.argtypes = [wintypes.HANDLE]
    kernel.CloseHandle.restype = wintypes.BOOL
    wait_exclusive_image_open(
        lambda: kernel.CreateFileW(str(exe), 0x80010000, 0, None, 3, 0x80, None),
        kernel.CloseHandle, ctypes.get_last_error, ctypes.c_void_p(-1).value, lane)


def package_snapshot(exe, notice):
    # Packaged tests run on disposable staged install/archive trees. Include
    # the entire app bundle on macOS, and the package root on Win/Linux.
    # For a developer executable without notices, inspect that file only.
    # Observe metadata (not user file contents), ignoring access times.
    if notice:
        root = next((parent for parent in exe.parents if parent.suffix == ".app"), exe.parent)
        paths = [root]
        for directory, dirs, files in os.walk(root, followlinks=False):
            paths.extend(Path(directory) / name for name in (*dirs, *files))
            require(len(paths) <= 4096, "Unexpected package tree size")
    else:
        root = exe.parent
        paths = [exe]
    result = {}
    for path in paths:
        meta = path.lstat()
        result[str(path.relative_to(root))] = (
            meta.st_mode, meta.st_size, meta.st_ino, meta.st_mtime_ns, meta.st_ctime_ns)
    return result


def smoke(exe, notice):
    require(exe.is_file(), "Missing packaged RustCode executable")
    if notice:
        require(exe.stat().st_size <= 128 * 1024 * 1024, "Executable exceeds existing updater per-file limit")
        text = notice.read_text(encoding="utf-8")
        require("rx-lsp 1.0.0" in text and "https://github.com/nmk-3/rx-lsp/" in text,
                "Missing bundled upstream source attribution")
        require("Permission is hereby granted" in text and "Copyright (c) 2026 nmk-3" in text,
                "Missing MIT license notice")
    before = package_snapshot(exe, notice)
    # The sentinel lane makes any profile/updater/GUI initialization visible.
    # The second lane mirrors Session::run's exact production worker launch.
    for production in (False, True):
        smoke_lane(exe, production)
        require(package_snapshot(exe, notice) == before, "Worker changed the package tree")
        if notice:
            verify_exclusive_image_open(exe, "production" if production else "sentinel")
            if os.name == "nt":
                require(package_snapshot(exe, notice) == before,
                        "Worker changed the package tree during exclusive verification")
    print(f"Bundled rx-lsp 1.0.0: {len(SAMPLES)} languages, diagnostics, hover, local definition/rename, clean exit (sentinel and production environments)")


def smoke_lane(exe, production):
    with tempfile.TemporaryDirectory(prefix="rustcode-bundled-lsp-") as directory:
        root = Path(directory)
        env = os.environ.copy()
        for key in ("DISPLAY", "WAYLAND_DISPLAY", "RUSTCODE_HOME", "HOME", "USERPROFILE",
                    "APPDATA", "LOCALAPPDATA", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME"):
            env.pop(key, None)
        for key, child in (("RUSTCODE_HOME", "profile"), ("HOME", "home"),
                           ("USERPROFILE", "home"), ("APPDATA", "appdata"),
                           ("LOCALAPPDATA", "localappdata"), ("XDG_CONFIG_HOME", "config"),
                           ("XDG_DATA_HOME", "data"), ("XDG_CACHE_HOME", "cache")):
            env[key] = str(root / child)
        # The engine and the worker must need neither a tool on PATH nor a GUI.
        env["PATH"] = ""
        env["NoDefaultCurrentDirectoryInExePath"] = "1"
        if production:
            # Intentionally no inherited PATH, profile, display, loader,
            # locale or other ambient settings. Match the app's worker.
            env = {"NoDefaultCurrentDirectoryInExePath": "1"} if os.name == "nt" else {}
        cwd = exe.parent if production else root
        bad = subprocess.run([str(exe), MODE, "extra"], input=b"", stdout=subprocess.PIPE,
                             stderr=subprocess.PIPE, cwd=cwd, env=env, timeout=8,
                             creationflags=FLAGS)
        require(bad.returncode == 2 and not bad.stdout, "Malformed worker arguments did not fail closed")
        with subprocess.Popen([str(exe), MODE], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                              stderr=subprocess.PIPE, cwd=cwd, env=env, creationflags=FLAGS) as proc:
            messages = queue.Queue()
            reader = threading.Thread(target=receive, args=(proc.stdout, messages), daemon=True)
            reader.start()
            serial = 0

            def send(method, params, request=False):
                nonlocal serial
                msg = {"jsonrpc": "2.0", "method": method, "params": params}
                if request:
                    serial += 1
                    msg["id"] = serial
                body = json.dumps(msg, ensure_ascii=False).encode()
                proc.stdin.write(f"Content-Length: {len(body)}\r\n\r\n".encode() + body)
                proc.stdin.flush()
                return serial

            def read():
                item = messages.get(timeout=8)
                if isinstance(item, Exception):
                    raise item
                require(item.get("jsonrpc") == "2.0", "Invalid JSON-RPC response")
                return item

            def request(method, params):
                id_ = send(method, params, True)
                response = read()
                require(response.get("id") == id_ and "error" not in response,
                        f"{method}: {response}")
                return response["result"]

            def diagnostics(uri):
                response = read()
                require(response.get("method") == "textDocument/publishDiagnostics"
                        and response["params"]["uri"] == uri, f"Unexpected notification: {response}")
                return response["params"]["diagnostics"]

            try:
                init = request("initialize", {"capabilities": {}, "processId": None, "rootUri": None})
                require(init["serverInfo"] == {"name": "rx-lsp", "version": "1.0.0"},
                        f"Worker is not pinned rx-lsp 1.0.0: {init}")
                caps = init["capabilities"]
                require(caps["textDocumentSync"]["change"] == 2 and caps["renameProvider"],
                        "Unexpected bundled capability set")
                require(not visible_windows(proc.pid), "Worker opened a visible window")
                send("initialized", {})
                for lang, (before, after) in SAMPLES.items():
                    uri = (root / f"sample-{lang}").as_uri()
                    doc = {"uri": uri}
                    send("textDocument/didOpen", {"textDocument": {
                        **doc, "languageId": lang, "version": 1, "text": before}})
                    issues = diagnostics(uri)
                    require(len(issues) == 1, f"{lang}: expected one invalid regex diagnostic: {issues}")
                    point = issues[0]["range"]["start"]
                    hover = request("textDocument/hover", {"textDocument": doc, "position": point})
                    require(hover and hover["contents"]["value"], f"{lang}: no regex hover")
                    send("textDocument/didChange", {"textDocument": {**doc, "version": 2},
                        "contentChanges": [{"text": after}]})
                    require(not diagnostics(uri), f"{lang}: correction did not clear diagnostics")
                    send("textDocument/didClose", {"textDocument": doc})
                    require(not diagnostics(uri), f"{lang}: close did not clear diagnostics")
                uri = (root / "local.rs").as_uri()
                doc = {"uri": uri}
                sample = "fn f() { let amount = 1; let y = amount + 2; }"
                send("textDocument/didOpen", {"textDocument": {
                    **doc, "languageId": "rust", "version": 1, "text": sample}})
                require(not diagnostics(uri), "Unexpected local Rust diagnostics")
                where = {"line": 0, "character": sample.rindex("amount")}
                defs = request("textDocument/definition", {"textDocument": doc, "position": where})
                require(defs, "Missing code definition")
                renamed = request("textDocument/rename", {"textDocument": doc, "position": where,
                                                        "newName": "total"})
                edits = renamed["changes"][uri]
                require(len(edits) == 2 and all(e["newText"] == "total" for e in edits),
                        "Unexpected bundled code rename")
                send("textDocument/didClose", {"textDocument": doc})
                require(not diagnostics(uri), "Close did not clear Rust diagnostics")
                require(not visible_windows(proc.pid), "Worker opened a visible window")
                request("shutdown", None)
                send("exit", None)
                proc.stdin.close()
                require(proc.wait(timeout=8) == 0, "Worker failed to exit normally")
                reader.join(timeout=2)
                require(not reader.is_alive(), "Worker left its pipe open")
            finally:
                if proc.poll() is None:
                    proc.kill()
                    proc.wait(timeout=8)
                if not proc.stdin.closed:
                    proc.stdin.close()
                proc.stdout.close()
            require(not proc.stderr.read(65537), "Worker emitted unexpected stderr")
        require(not list(root.iterdir()), "Worker wrote user profile or startup files")


if __name__ == "__main__":
    if len(sys.argv) not in (2, 3):
        raise SystemExit("Usage: smoke-bundled-rx-lsp.py EXECUTABLE [NOTICE]")
    smoke(Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve() if len(sys.argv) == 3 else None)
