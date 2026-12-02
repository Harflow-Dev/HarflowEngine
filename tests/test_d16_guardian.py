"""Mock-only guardian disconnect and cleanup-order regressions."""
import tempfile
import unittest
from pathlib import Path
import time
from unittest import mock

from d16_runtime.guardian import Guardian
from d16_runtime.policy import CustodyError
from d16_runtime import registration


class GuardianCleanupTests(unittest.TestCase):
    def guardian(self, base):
        guardian = Guardian.__new__(Guardian)
        guardian.base = Path(base)
        guardian.deadline = time.monotonic() + 100
        guardian.control = mock.Mock()
        guardian.roles = {"owner": {}, "writer": {}, "fake": {}}
        guardian.audit = mock.Mock()
        guardian.observer = mock.Mock()
        guardian.launch = mock.Mock()
        guardian.commands = []
        guardian.start_command = mock.Mock()
        return guardian

    def test_guardian_command_factory_retains_the_actual_owned_handle(self):
        with tempfile.TemporaryDirectory() as directory:
            guardian = self.guardian(directory)
            del guardian.start_command
            owned = mock.Mock()
            owned.child.pid = 909
            with mock.patch("d16_runtime.guardian.Command", return_value=owned):
                self.assertIs(guardian.start_command(["ps"], {"PATH": "/bin"}), owned)
            self.assertEqual(guardian.commands, [owned])
            guardian.audit.write.assert_called_once()
            self.assertIn(909, guardian.audit.write.call_args.kwargs.values())

    def test_driver_stdin_eof_selects_disconnect_action(self):
        guardian = Guardian.__new__(Guardian)
        guardian.deadline = time.monotonic() + 100
        guardian.driver = mock.Mock()
        guardian.driver.select.return_value = [object()]
        with mock.patch("d16_runtime.guardian.read_record", side_effect=CustodyError("control EOF")):
            self.assertEqual(guardian.driver_action(), "disconnect")

    def test_cleanup_closes_fake_channel_then_writer_then_owner_then_direct_helpers(self):
        with tempfile.TemporaryDirectory() as directory:
            guardian = self.guardian(directory)
            order = []
            guardian.control.close.side_effect = lambda: order.append("fake_abort")
            guardian.wait_gone = lambda role, seconds: order.append(f"wait_{role}") or True
            guardian.stop = lambda role: order.append(f"stop_{role}")
            guardian.launch.wait.side_effect = lambda: order.append("wait_launch")
            guardian.observer.close.side_effect = lambda timeout: order.append("close_observer_handle")
            retained = mock.Mock()
            retained.wait.side_effect = lambda: order.append("wait_retained_command")
            guardian.commands = [retained]
            with mock.patch("d16_runtime.guardian.case_inventory_clear",
                            side_effect=lambda roles, deadline, factory: order.append("case_inventory")), \
                 mock.patch("d16_runtime.guardian.holders_clear",
                            side_effect=lambda root, deadline, factory: order.append("holders")):
                guardian.cleanup()
            self.assertEqual(order, ["fake_abort", "wait_fake", "stop_writer", "stop_owner",
                                     "case_inventory", "holders", "wait_launch", "wait_retained_command",
                                     "close_observer_handle"])
            retained.wait.assert_called_once_with()

    def test_unregistered_case_aborts_channel_and_preserves_without_signals(self):
        with tempfile.TemporaryDirectory() as directory:
            guardian = self.guardian(directory)
            guardian.roles = None
            control = guardian.control
            with self.assertRaisesRegex(CustodyError, "bootstrap registration unresolved"):
                guardian.cleanup()
            control.close.assert_called_once()
            guardian.observer.close.assert_not_called()
            guardian.launch.wait.assert_not_called()

    def test_holder_warning_preserves_case_and_keeps_observer_open(self):
        with tempfile.TemporaryDirectory() as directory:
            guardian = self.guardian(directory)
            guardian.wait_gone = lambda role, seconds: True
            guardian.stop = mock.Mock()
            with mock.patch("d16_runtime.guardian.case_inventory_clear"), \
                 mock.patch("d16_runtime.guardian.holders_clear", side_effect=CustodyError("holder warning")), \
                 mock.patch("d16_runtime.guardian.time.monotonic", return_value=guardian.deadline + 1):
                with self.assertRaisesRegex(CustodyError, "holder warning"):
                    guardian.cleanup()
            guardian.observer.close.assert_not_called()
            guardian.launch.wait.assert_not_called()

    def test_cleanup_uses_one_absolute_cutoff_for_writer_and_owner(self):
        with tempfile.TemporaryDirectory() as directory:
            guardian = self.guardian(directory)
            start = time.monotonic()
            guardian.deadline = start + 100
            deadlines = []
            guardian.wait_gone = lambda role, seconds: True
            guardian.stop = lambda role: deadlines.append((role, guardian.cleanup_deadline))
            clock = iter((start + 1, start + 2, start + 3))
            with mock.patch("d16_runtime.guardian.time.monotonic", side_effect=lambda: next(clock)), \
                 mock.patch("d16_runtime.guardian.case_inventory_clear"), \
                 mock.patch("d16_runtime.guardian.holders_clear"):
                guardian.cleanup()
            self.assertEqual(deadlines, [("writer", start + 31), ("owner", start + 31)])

    def test_stop_refuses_signal_without_full_response_budget(self):
        with tempfile.TemporaryDirectory() as directory:
            guardian = self.guardian(directory)
            now = time.monotonic()
            guardian.cleanup_deadline = now + 14.9
            guardian.wait_gone = mock.Mock(return_value=False)
            with mock.patch("d16_runtime.guardian.time.monotonic", return_value=now):
                with self.assertRaisesRegex(CustodyError, "insufficient cleanup budget"):
                    guardian.stop("writer")
            guardian.observer.signal.assert_not_called()

    def test_stop_does_not_send_kill_when_remaining_response_budget_is_short(self):
        with tempfile.TemporaryDirectory() as directory:
            guardian = self.guardian(directory)
            now = time.monotonic()
            guardian.cleanup_deadline = now + 30
            guardian.wait_gone = mock.Mock(side_effect=(False, False))
            clock = iter((now, guardian.cleanup_deadline - 14.9))
            guardian.observer.signal.return_value = "signal sent"
            with mock.patch("d16_runtime.guardian.time.monotonic", side_effect=lambda: next(clock)):
                with self.assertRaisesRegex(CustodyError, "insufficient cleanup budget"):
                    guardian.stop("writer")
            guardian.observer.signal.assert_called_once_with("writer", "term")

    def test_holder_inspection_stderr_warning_is_not_treated_as_empty(self):
        command = mock.Mock()
        command.wait.return_value = (1, b"", b"lsof: warning")
        with mock.patch.object(registration, "Command", return_value=command):
            with self.assertRaisesRegex(CustodyError, "holders present or unknown"):
                registration.holders_clear(Path("/scratch"), 100)


if __name__ == "__main__":
    unittest.main()
