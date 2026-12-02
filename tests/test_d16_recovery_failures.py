"""Mock-only bounded run failure and stop-before-next-case behavior."""
import json
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from d16_runtime import recovery, recovery_host
from d16_runtime.policy import CustodyError


class RecoveryFailureTests(unittest.TestCase):
    def test_startup_failure_closes_owned_handles_and_records_unsettled_receipt(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            owner, observer = mock.Mock(), mock.Mock()
            owner.child.pid, owner.child.stdin.closed = 801, False
            owner.argv = ["/python", "-S", "-P", "-u", "owner", "A"]
            owner.receive.side_effect = CustodyError("ready frame EOF")
            owner.wait.return_value = 0
            observer.child.pid, observer.child.stdin.closed = 802, False
            observer.close.return_value = 0
            with mock.patch.object(recovery_host.time, "monotonic", return_value=100.0), \
                 mock.patch.object(recovery_host, "copy_sources", return_value=base / "observer"), \
                 mock.patch.object(recovery_host, "RecoveryObserver", return_value=observer), \
                 mock.patch.object(recovery_host, "Owner", return_value=owner), \
                 mock.patch.object(recovery_host.uuid, "uuid4", return_value=mock.Mock(hex="n" * 32)), \
                 mock.patch.object(recovery_host, "rehash_interpreters"):
                with self.assertRaisesRegex(CustodyError, "synthetic case failed; preserve"):
                    recovery_host.run_case({"observer": {"sha256": "a" * 64}}, base,
                                           "A", 200.0)
            receipt = json.loads((base / "A" / "receipt.json").read_text())
            self.assertFalse(receipt["settled"])
            self.assertIn("ready frame EOF", receipt["errors"][0])
            owner.child.stdin.close.assert_called_once_with()
            owner.wait.assert_called_once()
            observer.close.assert_called_once()
            owner.child.terminate.assert_not_called()
            owner.child.kill.assert_not_called()
            observer.child.terminate.assert_not_called()
            observer.child.kill.assert_not_called()

    def test_failed_first_cli_case_does_not_start_any_later_case(self):
        with tempfile.TemporaryDirectory() as directory:
            packet = {"cases": ["A", "B", "C", "D"]}
            selected = b"exact packet bytes"
            base = Path(directory)
            with mock.patch.object(recovery, "load_packet",
                                   return_value=(packet, selected)), \
                 mock.patch.object(recovery, "reserve_case", return_value=base), \
                 mock.patch.object(sys, "argv", ["recovery", "/p",
                                                   "--execute-sha256", "a" * 64]), \
                 mock.patch("d16_runtime.recovery_host.run_case",
                            side_effect=CustodyError("case A failed")) as run_case:
                with self.assertRaisesRegex(CustodyError, "case A failed"):
                    recovery.main()
            self.assertEqual([call.args[2] for call in run_case.call_args_list], ["A"])
            self.assertEqual((base / "selected-packet.json").read_bytes(), selected)
            self.assertEqual((base / "execute-selector.txt").read_text(), "a" * 64 + "\n")


if __name__ == "__main__":
    unittest.main()
