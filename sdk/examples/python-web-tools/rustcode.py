"""A small library for writing RustCode plugins in Python (standard library only).

See docs/plugins-process.md for usage. Copy this file into your plugin folder.

    import rustcode

    @rustcode.command("hello")
    def hello(context, arg):
        rustcode.editor.replace_selection("Hello!")

    rustcode.run()

Handlers are called one at a time. A request to the host waits for the reply before returning.
Output from print() appears in the RustCode "Output" panel.
"""
import collections
import json
import sys
import traceback

__all__ = [
    "RustCodeError", "command", "on", "on_ui", "run", "call", "stream", "log", "plugin",
    "editor", "languages", "commands", "window", "config", "storage", "timers", "tasks",
    "workspace", "fs", "process", "http", "clipboard",
]

_input = sys.stdin.buffer
_output = sys.stdout.buffer
# Standard output carries the protocol, so print() is redirected to standard error (the Output panel).
sys.stdout = sys.stderr

_commands = {}
_events = {}
_ui_handler = None
_task_handlers = {}
_backlog = collections.deque()
_next_id = 0

# Information received from initialize: {"id", "name", "dir"} and permissions.
plugin = {}


class RustCodeError(Exception):
    """The host refused the request. code is the JSON-RPC error number."""

    def __init__(self, code, message):
        super().__init__(message)
        self.code = code
        self.message = message


def command(command_id):
    """Register the function for the command with this id in plugin.toml [[commands]]. It receives (context, arg)."""
    def register(function):
        _commands[command_id] = function
        return function
    return register


def on(event):
    """Register an event function. It receives (context, data).

    event: "startup" "open" "save" "change" "close" "activeEditor" "config" "workspace"
    """
    def register(function):
        _events[event] = function
        return function
    return register


def on_ui(function):
    """Register a function that receives actions of parts without a command. It receives (event, context)."""
    global _ui_handler
    _ui_handler = function
    return function


def _send(message):
    data = json.dumps(message, ensure_ascii=False, allow_nan=False)
    # Lone surrogates cannot be sent, so replace them.
    _output.write(data.encode("utf-8", "replace") + b"\n")
    _output.flush()


def _read():
    while True:
        line = _input.readline()
        if not line:
            raise SystemExit(0)
        line = line.strip()
        if line:
            return json.loads(line.decode("utf-8"))


def call(method, /, **params):
    """Send a request to the host and wait for the result. Arguments whose value is None are not sent (pass method positionally)."""
    global _next_id
    _next_id += 1
    request_id = _next_id
    params = {key: value for key, value in params.items() if value is not None}
    _send({"jsonrpc": "2.0", "id": request_id, "method": method, "params": params})
    while True:
        message = _read()
        if "method" not in message and message.get("id") == request_id:
            error = message.get("error")
            if error:
                raise RustCodeError(error.get("code"), error.get("message"))
            return message.get("result")
        if message.get("method") == "shutdown":
            raise SystemExit(0)
        # Anything that arrives while waiting is handled after the current function finishes.
        _backlog.append(message)


def stream(callback, method, /, **params):
    """A request whose result arrives repeatedly. Returns the task number. callback receives {task, ok, value, error, done, context}."""
    task = call(method, **params)["task"]
    _task_handlers[task] = callback
    return task


def log(*values):
    """Write to the "Output" panel."""
    call("log", message=" ".join(str(v) for v in values))


class editor:
    @staticmethod
    def get():
        return call("editor.get")

    @staticmethod
    def get_text():
        return call("editor.getText")

    @staticmethod
    def get_selection():
        return call("editor.getSelection")

    @staticmethod
    def set_text(text, path=None):
        return call("editor.setText", text=text, path=path)

    @staticmethod
    def replace_selection(text, path=None):
        return call("editor.replaceSelection", text=text, path=path)

    @staticmethod
    def goto(line, col=1):
        return call("editor.goto", line=line, col=col)

    @staticmethod
    def open(path):
        return call("editor.open", path=str(path))

    @staticmethod
    def new_document(text, language=None):
        """Open a new unnamed tab with the given content. language is "json", "diff", "rust", etc. or an extension."""
        return call("editor.newDocument", text=text, language=language)

    @staticmethod
    def set_decorations(decorations, path=None):
        return call("editor.setDecorations", decorations=decorations, path=path)

    @staticmethod
    def set_diagnostics(diagnostics, path=None):
        return call("editor.setDiagnostics", diagnostics=diagnostics, path=path)


class languages:
    @staticmethod
    def set_completions(language, items):
        return call("languages.setCompletions", language=language, items=items)


class commands:
    @staticmethod
    def run(command_id, arg=None):
        return call("commands.run", command=command_id, arg=arg)


class window:
    @staticmethod
    def notify(message):
        return call("window.notify", message=str(message))

    @staticmethod
    def set_status(text, id="", tooltip="", command=None):
        return call("window.setStatus", id=id, text=text, tooltip=tooltip, command=command)

    @staticmethod
    def set_panel(widgets):
        return call("window.setPanel", widgets=widgets)

    @staticmethod
    def set_view(view, widgets):
        return call("window.setView", view=view, widgets=widgets)

    @staticmethod
    def view_values(view=""):
        return call("window.viewValues", view=view)

    @staticmethod
    def show_view(view):
        return call("window.showView", view=view)

    @staticmethod
    def quick_pick(items, title="", placeholder="", multiple=False):
        return call("window.quickPick", items=items, title=title, placeholder=placeholder, multiple=multiple)

    @staticmethod
    def input_box(title="", prompt="", value="", placeholder="", password=False):
        return call("window.inputBox", title=title, prompt=prompt, value=value,
                    placeholder=placeholder, password=password)

    @staticmethod
    def confirm(message, title="", buttons=None):
        return call("window.confirm", message=message, title=title, buttons=buttons)


class config:
    @staticmethod
    def get(key):
        return call("config.get", key=key)


class storage:
    @staticmethod
    def get(key):
        return call("storage.get", key=key)

    @staticmethod
    def set(key, value):
        # None means "delete". If the argument is not sent, the host treats it as null.
        return call("storage.set", key=key, value=value)

    @staticmethod
    def keys():
        return call("storage.keys")


class timers:
    @staticmethod
    def start(callback, delay_ms, repeat=False):
        return stream(callback, "timers.start", delayMs=delay_ms, repeat=repeat)


class tasks:
    @staticmethod
    def cancel(task):
        cancelled = call("tasks.cancel", task=task)
        if cancelled:
            _task_handlers.pop(task, None)
        return cancelled


class workspace:
    @staticmethod
    def root():
        return call("workspace.root")

    @staticmethod
    def list(path="", recursive=False):
        return call("workspace.list", path=path, recursive=recursive)

    @staticmethod
    def find_files(pattern, limit=None):
        return call("workspace.findFiles", pattern=pattern, limit=limit)

    @staticmethod
    def search(query, regex=False, case_sensitive=False, include=None, limit=None):
        return call("workspace.search", query=query, regex=regex, caseSensitive=case_sensitive,
                    include=include, limit=limit)

    @staticmethod
    def stat(path):
        """{exists, isFile, isDir, size, modifiedMs}。"""
        return call("workspace.stat", path=path)

    @staticmethod
    def read_file(path):
        return call("workspace.readFile", path=path)

    @staticmethod
    def write_file(path, text):
        return call("workspace.writeFile", path=path, text=text)

    @staticmethod
    def create_dir(path):
        return call("workspace.createDir", path=path)

    @staticmethod
    def rename(source, target):
        return call("workspace.rename", **{"from": source, "to": target})

    @staticmethod
    def delete(path, permanent=False):
        """Moves to the trash by default. With permanent=True it is deleted for good."""
        return call("workspace.delete", path=path, permanent=permanent)


class fs:
    @staticmethod
    def read_file(path):
        return call("fs.readFile", path=str(path))

    @staticmethod
    def write_file(path, text):
        return call("fs.writeFile", path=str(path), text=text)

    @staticmethod
    def list(path):
        return call("fs.list", path=str(path))

    @staticmethod
    def stat(path):
        return call("fs.stat", path=str(path))

    @staticmethod
    def create_dir(path):
        return call("fs.createDir", path=str(path))

    @staticmethod
    def rename(source, target):
        return call("fs.rename", **{"from": str(source), "to": str(target)})

    @staticmethod
    def delete(path, permanent=False):
        """Moves to the trash by default. With permanent=True it is deleted for good."""
        return call("fs.delete", path=str(path), permanent=permanent)


class process:
    @staticmethod
    def exec(command, cwd=None, stdin=None, timeout_ms=None):
        return call("process.exec", command=command, cwd=cwd, stdin=stdin, timeoutMs=timeout_ms)

    @staticmethod
    def spawn(command, callback, cwd=None):
        return stream(callback, "process.spawn", command=command, cwd=cwd)

    @staticmethod
    def write(task, data=None, close=False):
        """Send to the standard input of a spawned process. With close=True, input is closed afterwards."""
        return call("process.write", task=task, data=data, close=close)


class http:
    @staticmethod
    def request(url, method=None, headers=None, body=None, timeout_ms=None):
        return call("http.request", url=url, method=method, headers=headers, body=body, timeoutMs=timeout_ms)


class clipboard:
    @staticmethod
    def read_text():
        return call("clipboard.readText")

    @staticmethod
    def write_text(text):
        return call("clipboard.writeText", text=text)


def _handle(message):
    method = message.get("method")
    if method is None:
        return
    params = message.get("params") or {}
    request_id = message.get("id")
    if method == "shutdown":
        raise SystemExit(0)
    try:
        if method == "initialize":
            plugin.update(params.get("plugin") or {})
            plugin["permissions"] = params.get("permissions") or []
            _send({"jsonrpc": "2.0", "id": request_id, "result": {"events": sorted(_events)}})
            return
        if method == "command":
            handler = _commands.get(params["id"])
            if handler is None:
                raise LookupError(f"No function for command {params['id']} (register it with @rustcode.command)")
            handler(params.get("context") or {}, params.get("arg"))
        elif method == "event":
            handler = _events.get(params["name"])
            if handler:
                handler(params.get("context") or {}, params.get("data"))
        elif method == "ui":
            if _ui_handler:
                _ui_handler(params["event"], params.get("context") or {})
        elif method == "task":
            task = params["task"]
            handler = _task_handlers.get(task)
            if params.get("done"):
                _task_handlers.pop(task, None)
            if handler:
                handler(params)
    except Exception as error:
        traceback.print_exc()
        if request_id is not None:
            _send({"jsonrpc": "2.0", "id": request_id,
                   "error": {"code": -32002, "message": f"{type(error).__name__}: {error}"}})
        return
    if request_id is not None:
        _send({"jsonrpc": "2.0", "id": request_id, "result": None})


def run():
    """Keep handling calls from RustCode. Call this at the end of the plugin."""
    try:
        while True:
            _handle(_backlog.popleft() if _backlog else _read())
    except (KeyboardInterrupt, BrokenPipeError, OSError):
        pass
