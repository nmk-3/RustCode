"""The sample's open diagnostic and folder-to-editor jump agree on line endings."""
import importlib.util
from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

class TodoLinesTests(unittest.TestCase):
    def test_scan_goto_matches_open_diagnostic(self):
        found, opened, gotos = [], [], []
        document = {}
        def decorator(*_args):
            return lambda fn: fn
        api = SimpleNamespace(
            command=decorator, on=decorator, on_ui=lambda fn: fn,
            run=lambda: None, config=SimpleNamespace(get=lambda _key: "TODO"),
            editor=SimpleNamespace(
                get=lambda: document,
                set_diagnostics=lambda values, **_: found.extend(values),
                open=opened.append, goto=lambda line, col: gotos.append((line, col)),
            ),
        )
        source = Path(__file__).resolve().parents[1] / "examples" / "python-todo" / "main.py"
        spec = importlib.util.spec_from_file_location("todo_example_under_test", source)
        module = importlib.util.module_from_spec(spec)
        with patch.dict(sys.modules, {"rustcode": api}):
            spec.loader.exec_module(module)
        text = "prefix\fpart\u2028still\rpart\r\nTODO here\n"
        with tempfile.TemporaryDirectory() as root:
            path = Path(root) / "sample.txt"
            path.write_bytes(text.encode())
            document.update(path=str(path), text=text.replace("\r\n", "\n"))
            nodes, hits = module.scan(root, root)
            self.assertEqual(hits, 1)
            module.mark({"path": str(path)})
            module.on_ui({"kind": "select", "value": nodes[0]["children"][0]["id"]}, {})
            self.assertEqual(opened, [str(path)])
            self.assertEqual(gotos, [(2, 1)])
            self.assertEqual(found[0]["line"], 2)
