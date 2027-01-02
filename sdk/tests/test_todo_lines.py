"""The sample's open diagnostic and folder-to-editor jump agree on line endings."""
import importlib.util
from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

class TodoLinesTests(unittest.TestCase):
    def setUp(self):
        self.found, self.opened, self.gotos = [], [], []
        self.document, self.status, self.views = {}, {}, {}
        self.events, self.diagnostics_by_path = {}, {}
        def set_diagnostics(values, path=None):
            self.found[:] = values
            self.diagnostics_by_path[path] = list(values)
        def event_decorator(name):
            def register(fn):
                self.events[name] = fn
                return fn
            return register
        def decorator(*_args):
            return lambda fn: fn
        api = SimpleNamespace(
            command=decorator, on=event_decorator, on_ui=lambda fn: fn,
            run=lambda: None, config=SimpleNamespace(get=lambda _key: "TODO,要修正"),
            editor=SimpleNamespace(
                get=lambda: self.document,
                set_diagnostics=set_diagnostics,
                open=self.opened.append, goto=lambda line, col: self.gotos.append((line, col)),
            ),
            window=SimpleNamespace(
                set_status=lambda text, id="", **_: self.status.__setitem__(id, text),
                set_view=lambda name, widgets: self.views.__setitem__(name, widgets),
                show_view=lambda _name: None,
            ),
        )
        source = Path(__file__).resolve().parents[1] / "examples" / "python-todo" / "main.py"
        spec = importlib.util.spec_from_file_location("todo_example_under_test", source)
        module = importlib.util.module_from_spec(spec)
        with patch.dict(sys.modules, {"rustcode": api}):
            spec.loader.exec_module(module)
        self.module = module

    def test_scan_goto_matches_open_diagnostic(self):
        module = self.module
        text = "prefix\fpart\u2028still\rpart\r\nTODO here\n"
        with tempfile.TemporaryDirectory() as root:
            path = Path(root) / "sample.txt"
            path.write_bytes(text.encode())
            self.document.update(path=str(path), text=text.replace("\r\n", "\n"))
            nodes, hits = module.scan(root, root)
            self.assertEqual(hits, 1)
            module.mark({"path": str(path)})
            module.on_ui({"kind": "select", "value": nodes[0]["children"][0]["id"]}, {"workspace": root})
            self.assertEqual(self.opened, [str(path)])
            self.assertEqual(self.gotos, [(2, 1)])
            self.assertEqual(self.found[0]["line"], 2)

    def test_cp932_utf8_bom_and_positions_agree_with_open_text(self):
        module = self.module
        text = "前の行\r\n日本語 要修正 TODO\r\n"
        expected = text.replace("\r\n", "\n")
        for encoding in ("cp932", "utf-8", "utf-8-sig"):
            with self.subTest(encoding=encoding), tempfile.TemporaryDirectory() as root:
                path = Path(root) / "sample.txt"
                path.write_bytes(text.encode(encoding))
                self.assertEqual(module.read_lines(path), expected.split("\n"))
                nodes, hits = module.scan(root, root)
                self.assertEqual(hits, 1)
                child = nodes[0]["children"][0]
                self.assertEqual(child["label"], "日本語 要修正 TODO")
                self.assertEqual(child["detail"], "2 行")
                # The active editor reports the already decoded text.
                self.document.update(path=str(path), text=expected)
                module.mark({"path": str(path)})
                active = list(self.found)
                # Ordinary off-tab event takes the bounded disk path.
                self.document.update(path="", text="")
                module.mark({"path": str(path)})
                self.assertEqual(self.found, active)
                self.assertEqual((active[0]["line"], active[0]["col"], active[0]["endCol"]), (2, 5, 8))

    def test_malformed_bom_and_non_text_are_excluded_without_replacement(self):
        for data in (b"\xef\xbb\xbf\x82", b"a\0TODO", b"\x82", b"\xa0TODO", b"\xffTODO"):
            with self.subTest(data=data):
                self.assertIsNone(self.module.decode_text(data))
        self.assertEqual(self.module.decode_text(b"ASCII TODO"), "ASCII TODO")
        # Exercise the size checks with only small fixture values.
        with tempfile.TemporaryDirectory() as root:
            path = Path(root) / "sample.txt"
            path.write_bytes(b"TODO")
            with patch.object(self.module, "MAX_FILE_BYTES", 4):
                self.assertEqual(self.module.read_lines(path), ["TODO"])
            with patch.object(self.module, "MAX_FILE_BYTES", 3):
                self.assertIsNone(self.module.read_lines(path))
                # Simulate size metadata stale before reading the same small file.
                with patch.object(self.module.os.path, "getsize", return_value=3):
                    self.assertIsNone(self.module.read_lines(path))

    def test_workspace_event_clears_board_status_and_old_selection(self):
        module = self.module
        with tempfile.TemporaryDirectory() as root, tempfile.TemporaryDirectory() as other:
            path = Path(root) / "first.txt"
            path.write_text("TODO first", encoding="utf-8")
            second = Path(other) / "second.txt"
            second.write_text("TODO second", encoding="utf-8")
            module.show(root, root)
            old = self.views["todo"][-1]["nodes"][0]["children"][0]["id"]
            self.assertEqual(self.status["todo"], "TODO 1")
            module.show(root, root)
            replacement = self.views["todo"][-1]["nodes"][0]["children"][0]["id"]
            self.assertNotEqual(old, replacement)
            module.on_ui({"kind": "select", "value": old}, {"workspace": root})
            self.assertEqual(self.opened, [])
            old = replacement
            module.on_ui({"kind": "select", "value": old}, {"workspace": other})
            self.assertEqual(self.opened, [])
            for absent in ("", None):
                self.events["workspace"]({"workspace": absent}, None)
                self.assertEqual(self.status["todo"], "")
                self.assertFalse(any(w["type"] == "tree" for w in self.views["todo"]))
                module.on_ui({"kind": "select", "value": old}, {"workspace": root})
            self.assertEqual(self.opened, [])
            self.events["workspace"]({"workspace": other}, None)
            self.assertEqual(self.status["todo"], "")
            self.assertFalse(any(w["type"] == "tree" for w in self.views["todo"]))
            module.show(other, other)
            new = self.views["todo"][-1]["nodes"][0]["children"][0]["id"]
            self.assertNotEqual(old, new)
            module.on_ui({"kind": "select", "value": old}, {"workspace": other})
            module.on_ui({"kind": "select", "value": new}, {"workspace": other})
            self.assertEqual(self.opened, [str(second)])
            self.assertEqual(self.gotos, [(1, 1)])

    def test_empty_active_buffer_does_not_reuse_on_disk_todo(self):
        with tempfile.TemporaryDirectory() as root:
            path = Path(root) / "sample.txt"
            path.write_text("TODO old", encoding="utf-8")
            self.document.update(path=str(path), text="")
            self.found.append({"message": "old diagnostic"})
            self.module.mark({"path": str(path)})
            self.assertEqual(self.found, [])

    def test_unreadable_off_tab_clears_only_that_document_diagnostic(self):
        self.document.update(path="another-open-document.txt", text="unchanged")
        self.diagnostics_by_path["previous.txt"] = [{"message": "old"}]
        self.diagnostics_by_path["another-open-document.txt"] = [{"message": "keep"}]
        # The existing file-reading path returns None for an unreadable or
        # unsupported document. No real filesystem traversal is needed here.
        with patch.object(self.module, "read_lines", return_value=None):
            self.module.mark({"path": "previous.txt"})
        self.assertEqual(self.diagnostics_by_path["previous.txt"], [])
        self.assertEqual(self.diagnostics_by_path["another-open-document.txt"], [{"message": "keep"}])
