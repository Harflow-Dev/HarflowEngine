"""Command handle semantics without launching subprocesses."""
import unittest
from unittest import mock

from d16_runtime.commands import Command


class CommandWaitTests(unittest.TestCase):
    def test_wait_is_idempotent_after_terminal_result(self):
        command = Command.__new__(Command)
        command.result = (0, b"out", b"")
        command.child = mock.Mock()
        self.assertEqual(command.wait(), (0, b"out", b""))
        self.assertEqual(command.wait(), (0, b"out", b""))
        command.child.wait.assert_not_called()


if __name__ == "__main__":
    unittest.main()
