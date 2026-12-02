"""Driver failure cleanup tests using fake child handles only."""
import io
import json
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from d16_runtime import driver
from d16_runtime.policy import CustodyError


class _Selector:
    def __init__(self):
        self.key = mock.Mock()
        self.key.fileobj = None
        self.reads = []

    def __enter__(self):
        return self

    def __exit__(self, *_args):
        return False

    def register(self, fileobj, *_args):
        self.key.fileobj = fileobj

    def select(self, _timeout):
        return [(self.key, None)]

    def unregister(self, _fileobj):
        pass


class _Child:
    def __init__(self):
        self.stdin = io.BytesIO()
        self.stdout = mock.Mock()
        self.stdout.fileno.return_value = 44
        self.pid = 4242
        self._polls = iter((None, None, None, 0, 0))
        self.wait_timeouts = []

    def poll(self):
        return next(self._polls)

    def wait(self, timeout):
        self.wait_timeouts.append(timeout)
        return 0


class DriverFailureTests(unittest.TestCase):
    def test_prepare_refuses_evidence_parent_that_makes_unix_socket_path_too_long(self):
        with tempfile.TemporaryDirectory() as directory:
            parent = (Path(directory) / ("p" * 80)).resolve()
            parent.mkdir(mode=0o700)
            with mock.patch("d16_runtime.driver.pin", side_effect=lambda path, _digest: Path(path)), \
                 mock.patch("d16_runtime.driver.subprocess.Popen") as popen:
                with self.assertRaisesRegex(CustodyError, "shorter private evidence parent"):
                    driver.prepare(parent, Path("/tmp/ctl"), "ctl-pin",
                                   Path("/tmp/observer"), "observer-pin", "commit")
                popen.assert_not_called()

    def test_pre_ready_failure_closes_driver_pipe_and_waits_for_guardian_handle(self):
        child = _Child()
        selector = _Selector()
        output = iter((b"D16-GUARDIAN final {\"cleanup\":\"settled\"}\n", b""))
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            spec = base / "spec.json"
            spec.write_text(json.dumps({"mode": "disconnect"}))
            with mock.patch("d16_runtime.driver.subprocess.Popen", return_value=child), \
                 mock.patch("d16_runtime.driver.read_record", side_effect=CustodyError("not ready")), \
                 mock.patch("d16_runtime.driver.selectors.DefaultSelector", return_value=selector), \
                 mock.patch("d16_runtime.driver.os.read", side_effect=lambda _fd, _size: next(output)):
                with self.assertRaisesRegex(CustodyError, "not ready"):
                    driver.run(base, spec, "disconnect")
            self.assertTrue(child.stdin.closed)
            self.assertEqual(len(child.wait_timeouts), 1)
            self.assertGreater(child.wait_timeouts[0], 0)
            self.assertIn('"guardian_exit": 0', (base / "driver.json").read_text())
            self.assertNotIn('"status": "pass"', (base / "driver.json").read_text())

    def test_failure_wait_timeout_preserves_live_guardian_handle(self):
        child = _Child()
        child.poll = mock.Mock(return_value=None)
        selector = _Selector()
        selector.select = mock.Mock(return_value=[])
        with mock.patch("d16_runtime.driver.selectors.DefaultSelector", return_value=selector), \
             mock.patch("d16_runtime.driver.time.monotonic", side_effect=(1, 10)):
            with self.assertRaisesRegex(CustodyError, "guardian wait unresolved"):
                driver.await_guardian(child, 5)
        self.assertTrue(child.stdin.closed)
        self.assertEqual(child.wait_timeouts, [])


if __name__ == "__main__":
    unittest.main()
