"""Host command logging, bounds, and timeout settlement behavior."""
import json
import os
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from d16_runtime import mounted_commands
from d16_runtime.mounted_commands import HostCommands
from d16_runtime.policy import CustodyError


class _Input:
    def __init__(self):
        self.data = bytearray()
        self.closed = False

    def write(self, value):
        self.data.extend(value)

    def close(self):
        self.closed = True


class _Child:
    def __init__(self, pid=707, code=0, polls=None, stdout=b"", stderr=b""):
        self.pid = pid
        self.returncode = code
        self.polls = list(polls or ())
        self.stdin = _Input()
        self.wait_calls = []
        self.stdout, self._stdout_write = self._pipe(stdout)
        self.stderr, self._stderr_write = self._pipe(stderr)

    @staticmethod
    def _pipe(data):
        read_fd, write_fd = os.pipe()
        if data:
            os.write(write_fd, data)
        os.close(write_fd)
        return os.fdopen(read_fd, "rb", buffering=0), write_fd

    def poll(self):
        if self.polls:
            value = self.polls.pop(0)
            return value
        return self.returncode

    def wait(self, timeout=None):
        self.wait_calls.append(timeout)
        return self.returncode


class MountedCommandTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.base = Path(self.temporary.name)

    def test_success_records_exact_initializer_input_and_actual_wait(self):
        child = _Child(stdout=b"null\n")
        controller = HostCommands(self.base, {"PATH": "/usr/bin:/bin"},
                                  popen=lambda *args, **kwargs: child,
                                  clock=lambda: 10.0)
        try:
            with mock.patch.object(mounted_commands.subprocess, "Popen",
                                   side_effect=AssertionError("real process spawn")):
                result = controller.run(["hf-fixture-seed", "initialize_empty"], 30,
                                        stdin=b"{}")
            self.assertEqual(result["code"], 0)
            self.assertEqual(result["stdout"], b"null\n")
            self.assertEqual(child.stdin.data, b"{}")
            self.assertTrue(child.stdin.closed)
            rows = [json.loads(line) for line in
                    (self.base / "mounted-commands.jsonl").read_text().splitlines()]
            self.assertEqual([row["event"] for row in rows], ["intent", "spawn", "wait"])
            self.assertEqual(rows[0]["stdin_hex"], "7b7d")
            self.assertEqual(rows[-1]["actual_exit"], 0)
            self.assertFalse(rows[-1]["timed_out"])
        finally:
            controller.close()

    def test_late_success_after_deadline_is_preserved_and_blocks_next_effect(self):
        child = _Child(code=0, polls=[None, None, 0])
        ticks = iter((0, 0, 0, 0, 0.2, 0.2, 0.2))

        def clock():
            try:
                return next(ticks)
            except StopIteration:
                return 0.2
        spawn_calls = []

        def popen(*args, **kwargs):
            spawn_calls.append(args[0])
            return child

        controller = HostCommands(self.base, {"PATH": "/usr/bin:/bin"},
                                  popen=popen, clock=clock)
        try:
            with self.assertRaisesRegex(CustodyError, "host command timeout/cap/warning/exit; preserve"):
                controller.run(["/usr/bin/hdiutil", "attach"], 0.1)
            self.assertTrue(controller.failed)
            with self.assertRaisesRegex(CustodyError, "previous host command unresolved or failed"):
                controller.run(["/usr/bin/diskutil", "info"], 10)
            self.assertEqual(spawn_calls, [["/usr/bin/hdiutil", "attach"]])
            rows = [json.loads(line) for line in
                    (self.base / "mounted-commands.jsonl").read_text().splitlines()]
            self.assertIn("deadline", [row["event"] for row in rows])
            wait = next(row for row in rows if row["event"] == "wait")
            self.assertTrue(wait["timed_out"])
            self.assertEqual(wait["actual_exit"], 0)
        finally:
            controller.close()

    def test_stderr_warning_is_a_fatal_preserve_outcome(self):
        child = _Child(stderr=b"warning\n")
        calls = []
        controller = HostCommands(self.base, {}, popen=lambda *args, **kwargs: calls.append(args[0]) or child,
                                  clock=lambda: 1.0)
        try:
            with self.assertRaisesRegex(CustodyError, "host command timeout/cap/warning/exit; preserve"):
                controller.run(["/usr/bin/hdiutil", "info", "-plist"], 10)
            self.assertEqual(calls, [["/usr/bin/hdiutil", "info", "-plist"]])
        finally:
            controller.close()

    def test_spawn_journal_failure_still_waits_for_child_and_blocks_next_command(self):
        child = _Child()
        popen_calls = []
        controller = HostCommands(self.base, {"PATH": "/usr/bin:/bin"},
                                  popen=lambda *args, **kwargs: popen_calls.append(args[0]) or child,
                                  clock=lambda: 1.0)
        journal = controller.journal

        def fail_spawn(event, **values):
            if event == "spawn":
                raise OSError("injected spawn journal failure")
            return journal(event, **values)

        with mock.patch.object(controller, "journal", side_effect=fail_spawn), \
             mock.patch.object(mounted_commands.subprocess, "Popen",
                               side_effect=AssertionError("real process spawn")):
            with self.assertRaises((OSError, CustodyError)):
                controller.run(["/usr/bin/hdiutil", "attach"], 10)
            with self.assertRaisesRegex(CustodyError, "previous host command"):
                controller.run(["/usr/bin/diskutil", "info"], 10)

        self.assertEqual(popen_calls, [["/usr/bin/hdiutil", "attach"]])
        self.assertEqual(len(child.wait_calls), 1)
        self.assertTrue(controller.failed)
        with self.assertRaisesRegex(CustodyError, "host command audit failed"):
            controller.close()
        self.assertTrue(controller.log.closed)


if __name__ == "__main__":
    unittest.main()
