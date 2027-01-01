"""Pure API-stub tests for the bounded Windows package image verification."""
import contextlib
import importlib.util
import io
from pathlib import Path
import unittest


SCRIPT = Path(__file__).with_name("smoke-bundled-rx-lsp.py")
SPEC = importlib.util.spec_from_file_location("bundled_lsp_smoke", SCRIPT)
SMOKE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(SMOKE)


class Clock:
    def __init__(self):
        self.now = 0.0
        self.sleeps = []

    def monotonic(self):
        return self.now

    def sleep(self, seconds):
        self.sleeps.append(seconds)
        self.now += seconds


class FileApi:
    def __init__(self, errors, close_ok=True):
        # None means a valid handle; otherwise return INVALID_HANDLE_VALUE.
        # Retain the final result for the permanent-violation control.
        self.errors = list(errors)
        self.close_ok = close_ok
        self.calls = 0
        self.closed = []
        self.error = None

    def create(self):
        self.calls += 1
        self.error = self.errors[0]
        if len(self.errors) > 1:
            self.errors.pop(0)
        return 123 if self.error is None else -1

    def close(self, handle):
        self.closed.append(handle)
        return self.close_ok

    def last_error(self):
        return self.error


class ExclusiveImageVerificationTests(unittest.TestCase):
    def run_probe(self, api, clock, lane="sentinel"):
        SMOKE.wait_exclusive_image_open(
            api.create, api.close, api.last_error, -1, lane,
            monotonic=clock.monotonic, sleep=clock.sleep)

    def test_immediate_success_closes_exact_handle(self):
        api, clock = FileApi([None]), Clock()
        self.run_probe(api, clock)
        self.assertEqual(api.calls, 1)
        self.assertEqual(api.closed, [123])
        self.assertEqual(clock.sleeps, [])

    def test_transient_sharing_violation_requires_real_success(self):
        api, clock = FileApi([32, 32, None]), Clock()
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            self.run_probe(api, clock, "production")
        self.assertEqual(api.calls, 3)
        self.assertEqual(api.closed, [123])
        self.assertEqual(clock.sleeps, [SMOKE.IMAGE_SHARE_INTERVAL] * 2)
        self.assertIn("production", output.getvalue())
        self.assertIn("first Win32 error 32", output.getvalue())
        self.assertIn("passed after 0.200s", output.getvalue())

    def test_permanent_sharing_violation_fails_at_deadline(self):
        api, clock = FileApi([32]), Clock()
        with contextlib.redirect_stdout(io.StringIO()):
            with self.assertRaisesRegex(RuntimeError, r"sentinel: Worker image still held: Win32 error 32.*elapsed 4\.000s"):
                self.run_probe(api, clock)
        self.assertEqual(api.closed, [])
        self.assertAlmostEqual(clock.now, SMOKE.IMAGE_SHARE_WAIT)
        self.assertGreater(api.calls, 1)
        self.assertLessEqual(api.calls, 42)
        self.assertTrue(all(0 < delay <= SMOKE.IMAGE_SHARE_INTERVAL for delay in clock.sleeps))

    def test_any_other_error_including_33_fails_immediately(self):
        for error in (33, 5, 2):
            with self.subTest(error=error):
                api, clock = FileApi([error, None]), Clock()
                with contextlib.redirect_stdout(io.StringIO()):
                    with self.assertRaisesRegex(RuntimeError, f"Win32 error {error}"):
                        self.run_probe(api, clock)
                self.assertEqual(api.calls, 1)
                self.assertEqual(api.closed, [])
                self.assertEqual(clock.sleeps, [])

    def test_other_error_after_retry_stops_without_opening_another_handle(self):
        api, clock = FileApi([32, 5, None]), Clock()
        with contextlib.redirect_stdout(io.StringIO()):
            with self.assertRaisesRegex(RuntimeError, r"Win32 error 5.*first error 32"):
                self.run_probe(api, clock)
        self.assertEqual(api.calls, 2)
        self.assertEqual(api.closed, [])
        self.assertEqual(clock.sleeps, [SMOKE.IMAGE_SHARE_INTERVAL])

    def test_handle_acquired_after_deadline_is_closed_but_not_accepted(self):
        api, clock = FileApi([32, None]), Clock()

        def create():
            handle = api.create()
            if handle == 123:
                clock.now = SMOKE.IMAGE_SHARE_WAIT
            return handle

        with contextlib.redirect_stdout(io.StringIO()):
            with self.assertRaisesRegex(RuntimeError, "succeeded after its deadline"):
                SMOKE.wait_exclusive_image_open(
                    create, api.close, api.last_error, -1, "production",
                    monotonic=clock.monotonic, sleep=clock.sleep)
        self.assertEqual(api.calls, 2)
        self.assertEqual(api.closed, [123])

    def test_close_failure_is_not_retried(self):
        api, clock = FileApi([None], close_ok=False), Clock()
        with self.assertRaisesRegex(RuntimeError, "Could not close exclusive verification handle"):
            self.run_probe(api, clock)
        self.assertEqual(api.calls, 1)
        self.assertEqual(api.closed, [123])
        self.assertEqual(clock.sleeps, [])


if __name__ == "__main__":
    unittest.main()
