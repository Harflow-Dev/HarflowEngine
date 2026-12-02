"""Guardian handle ownership survives a mounted journal failure."""
import json
import os
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from d16_runtime import driver


class _Input:
    closed = False

    def close(self):
        self.closed = True


class _Child:
    def __init__(self):
        read_fd, write_fd = os.pipe()
        os.close(write_fd)
        self.stdin = _Input()
        self.stdout = os.fdopen(read_fd, "rb", buffering=0)
        self.pid = 818
        self.returncode = 0
        self.polls = [None, 0]

    def poll(self):
        return self.polls.pop(0) if self.polls else self.returncode

    def wait(self, timeout=None):
        return self.returncode


class MountedDriverTests(unittest.TestCase):
    def test_spawn_journal_error_still_settles_child_and_records_exit(self):
        with tempfile.TemporaryDirectory() as temporary:
            base = Path(temporary) / "case"
            base.mkdir(mode=0o700)
            spec = base / "spec.json"
            spec.write_text(json.dumps({"mode": "output-control"}), encoding="utf-8")
            child = _Child()

            def journal(event, **values):
                if event == "guardian-spawn":
                    raise OSError("injected journal fsync failure")

            with mock.patch.object(driver.subprocess, "Popen", return_value=child) as popen, \
                 mock.patch.object(driver.time, "monotonic", return_value=10.0), \
                 mock.patch.object(driver, "await_guardian", wraps=driver.await_guardian) as settle:
                with self.assertRaisesRegex(OSError, "journal fsync failure"):
                    driver.run(base, spec, "output-control", journal=journal,
                               harness_path=base / "harness")

            popen.assert_called_once()
            argv = popen.call_args.args[0]
            self.assertIn("-P", argv)
            self.assertEqual(popen.call_args.kwargs["cwd"], base)
            settle.assert_called_once_with(child, 315.0)
            self.assertTrue(child.stdin.closed)
            record = json.loads((base / "driver.json").read_text(encoding="utf-8"))
            self.assertEqual(record["guardian_pid"], child.pid)
            self.assertEqual(record["guardian_exit"], 0)
            self.assertEqual(record["records"], [])
            self.assertEqual((base / "guardian.stderr").read_bytes(), b"")
            child.stdout.close()


if __name__ == "__main__":
    unittest.main()
