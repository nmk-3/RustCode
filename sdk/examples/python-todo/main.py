"""フォルダー全体の TODO を集めるプラグイン(Python の例)。

ファイルの走査はこのプロセスで行うので、時間がかかっても RustCode の画面は止まりません。
"""
import os
import re

import rustcode

SKIP_FOLDERS = {".git", "node_modules", "target", "__pycache__", "dist", "build", ".venv"}
MAX_FILES = 5000
MAX_HITS = 500
MAX_FILE_BYTES = 1024 * 1024

# 画面の項目の id から、(ファイルのパス, 行) を引く。
_places = {}


def pattern():
    words = [w.strip() for w in rustcode.config.get("keywords").split(",") if w.strip()]
    return re.compile("|".join(re.escape(w) for w in words) if words else r"(?!)")


def read_lines(path):
    """テキストファイルの行。大きいものや、バイナリは None。"""
    try:
        if os.path.getsize(path) > MAX_FILE_BYTES:
            return None
        with open(path, "rb") as file:
            data = file.read()
    except OSError:
        return None
    if b"\0" in data:
        return None
    # RustCode normalizes CRLF, then counts only LF (not form feed, CR or U+2028).
    return data.decode("utf-8-sig", "replace").replace("\r\n", "\n").split("\n")


def scan(root, top):
    """top の中を調べて、木の部品にして返す。root は開いているフォルダー。"""
    wanted = pattern()
    nodes, files, hits = [], 0, 0
    _places.clear()
    for folder, folders, names in os.walk(top):
        folders[:] = sorted(f for f in folders if f not in SKIP_FOLDERS)
        for name in sorted(names):
            if files >= MAX_FILES or hits >= MAX_HITS:
                return nodes, hits
            files += 1
            path = os.path.join(folder, name)
            children = []
            for number, line in enumerate(read_lines(path) or [], start=1):
                if hits >= MAX_HITS or not wanted.search(line):
                    continue
                hits += 1
                node_id = f"hit{hits}"
                _places[node_id] = (path, number)
                children.append({"id": node_id, "label": line.strip()[:120], "detail": f"{number} 行"})
            if children:
                relative = os.path.relpath(path, root)
                nodes.append({"id": relative, "label": relative, "detail": str(len(children)),
                              "expanded": True, "children": children})
    return nodes, hits


def show(root, top):
    widgets = [{"type": "button", "text": "もう一度調べる", "command": "scan", "primary": True}]
    if not root:
        widgets.append({"type": "label", "text": "フォルダーを開いてください。", "tone": "dim"})
    else:
        nodes, hits = scan(root, top)
        widgets.append({"type": "label", "text": f"{hits} 件", "tone": "dim"})
        widgets.append({"type": "tree", "id": "hits", "nodes": nodes})
        rustcode.window.set_status(f"TODO {hits}", id="todo", tooltip="TODO ボードを更新", command="scan")
    rustcode.window.set_view("todo", widgets)


@rustcode.command("scan")
def scan_all(context, arg):
    show(context["workspace"], context["workspace"])
    rustcode.window.show_view("todo")


@rustcode.command("scan-folder")
def scan_folder(context, arg):
    # エクスプローラーの右クリックでは、arg に {path, isDir} が入る。
    # ほかから引数なしで呼ばれたときは、開いているフォルダー全体を調べる。
    path = arg.get("path") if isinstance(arg, dict) else None
    show(context["workspace"], path or context["workspace"])
    rustcode.window.show_view("todo")


@rustcode.on_ui
def on_ui(event, context):
    if event["kind"] == "open":
        show(context["workspace"], context["workspace"])
    elif event["kind"] == "select" and event["value"] in _places:
        path, line = _places[event["value"]]
        rustcode.editor.open(path)
        rustcode.editor.goto(line, 1)


def mark(context):
    """表示中のファイルの TODO を「問題」パネルにも出す。"""
    if not context["path"]:
        return
    wanted = pattern()
    found = []
    # 本文を読めないとき(別のタブへ切り替わった、このプラグインが開いた)は、ファイルから読む。
    current = rustcode.editor.get()
    text = current["text"] if current["path"] == context["path"] else ""
    lines = text.split("\n") if text else read_lines(context["path"])
    if lines is None:
        return
    for number, line in enumerate(lines, start=1):
        match = wanted.search(line)
        if match and len(found) < MAX_HITS:
            found.append({"line": number, "col": match.start() + 1, "endLine": number,
                          "endCol": match.end() + 1, "severity": "info", "message": line.strip()[:200]})
    rustcode.editor.set_diagnostics(found, path=context["path"])


@rustcode.on("open")
def on_open(context, data):
    mark(context)


@rustcode.on("save")
def on_save(context, data):
    mark(context)


rustcode.run()
