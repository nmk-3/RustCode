"""通信、クリップボード、外部プログラムを使うプラグインの例(Python)。

どの処理も、時間がかかっても RustCode の画面は止まりません(別のスレッドで行われます)。
"""
import os

import rustcode


@rustcode.command("fetch")
def fetch(context, arg):
    url = context["selection"].strip()
    if not url.startswith(("http://", "https://")):
        url = rustcode.window.input_box(title="URL の内容を挿入", prompt="http:// か https:// で始まる URL", value=url)
    if not url:
        return
    timeout = int(rustcode.config.get("timeout")) * 1000
    try:
        response = rustcode.http.request(url, timeout_ms=timeout)
    except rustcode.RustCodeError as error:
        rustcode.window.notify(f"取得できません: {error}")
        return
    if response["status"] != 200:
        rustcode.window.notify(f"取得できません: HTTP {response['status']}")
        return
    suffix = "(途中まで)" if response["truncated"] else ""
    # 待っている間に別のファイルへ切り替わっても、書き換えないように path を付ける。
    if context["path"]:
        rustcode.editor.replace_selection(response["body"], path=context["path"])
    else:
        # 無題のタブは path で区別できないので、書き換えずに新しいタブへ出す。
        rustcode.editor.new_document(response["body"])
    rustcode.window.notify(f"{len(response['body'])} 文字を挿入しました{suffix}")


@rustcode.command("copy-path")
def copy_path(context, arg):
    if not context["path"]:
        rustcode.window.notify("保存されたファイルがありません")
        return
    rustcode.clipboard.write_text(context["path"])
    rustcode.window.notify("パスをコピーしました")


@rustcode.command("git-status")
def git_status(context, arg):
    root = context["workspace"]
    if not root:
        rustcode.window.notify("フォルダーを開いてください")
        return
    # -z は日本語の名前をそのまま返す。パスはリポジトリの先頭からになる。
    top = rustcode.process.exec(["git", "rev-parse", "--show-toplevel"], cwd=root, timeout_ms=10000)
    result = rustcode.process.exec(["git", "status", "--short", "-z"], cwd=root, timeout_ms=10000)
    if result["code"] != 0:
        rustcode.window.notify(f"git が失敗しました: {result['stderr'].strip()}")
        return
    items = []
    entries = iter(result["stdout"].split("\0"))
    for entry in entries:
        if not entry:
            continue
        status, name = entry[:2].strip(), entry[3:]
        if "R" in status or "C" in status:
            next(entries, None)  # 元の名前
        items.append({"label": name, "description": status, "value": name})
    if not items:
        rustcode.window.notify("変更はありません")
        return
    chosen = rustcode.window.quick_pick(items, title="変更のあるファイル")
    if chosen:
        rustcode.editor.open(os.path.normpath(os.path.join(top["stdout"].rstrip("\n"), chosen)))


rustcode.run()
