"""Run with: python -B sdk/tests/test_python_protocol.py"""
import importlib.util
import io
import json
from pathlib import Path
import sys
import unittest
from unittest.mock import patch


class ProtocolTests(unittest.TestCase):
    def test_close_only_and_cancellation(self):
        source = Path(__file__).resolve().parents[1] / "python" / "rustcode.py"
        spec = importlib.util.spec_from_file_location("rustcode_sdk_under_test", source)
        sdk = importlib.util.module_from_spec(spec)
        replies = [
            {"id": 1, "result": None}, {"id": 2, "result": False}, {"id": 3, "result": True},
        ]
        incoming = io.BytesIO(b"".join(json.dumps(reply).encode() + b"\n" for reply in replies))
        outgoing = io.BytesIO()
        with patch.object(sys, "stdin", io.TextIOWrapper(incoming)), \
                patch.object(sys, "stdout", io.TextIOWrapper(outgoing)):
            spec.loader.exec_module(sdk)
            sdk.process.write(42, close=True)
            handler = object()
            sdk._task_handlers[42] = handler
            self.assertFalse(sdk.tasks.cancel(42))
            self.assertIs(sdk._task_handlers[42], handler)
            self.assertTrue(sdk.tasks.cancel(42))
            self.assertNotIn(42, sdk._task_handlers)
            messages = [json.loads(line) for line in outgoing.getvalue().splitlines()]
        self.assertEqual([(m["method"], m["params"]) for m in messages], [
            ("process.write", {"task": 42, "close": True}),
            ("tasks.cancel", {"task": 42}), ("tasks.cancel", {"task": 42}),
        ])


if __name__ == "__main__":
    unittest.main()
