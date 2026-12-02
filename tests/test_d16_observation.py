"""Mocked observation and fixed-deadline cleanup behavior for D16."""
import unittest
from unittest import mock

from d16_runtime.guardian import Guardian
from d16_runtime.policy import CustodyError


class WaitGoneTests(unittest.TestCase):
    def guardian(self, *, deadline=100, cleanup_deadline=None):
        guardian = Guardian.__new__(Guardian)
        guardian.deadline = deadline
        if cleanup_deadline is not None:
            guardian.cleanup_deadline = cleanup_deadline
        guardian.observer = mock.Mock()
        guardian.audit = mock.Mock()
        return guardian

    def test_unknown_then_dead_is_positive_exit_proof_for_same_sealed_role(self):
        guardian = self.guardian(deadline=100)
        guardian.observer.observe.side_effect = ("unknown", "dead")
        clock = iter((10, 10, 10, 10))
        with mock.patch("d16_runtime.guardian.time.monotonic", side_effect=lambda: next(clock)), \
             mock.patch("d16_runtime.guardian.time.sleep") as sleep:
            self.assertTrue(guardian.wait_gone("writer", 5))
        self.assertEqual(guardian.observer.observe.call_args_list,
                         [mock.call("writer"), mock.call("writer")])
        self.assertEqual(guardian.observer.register.call_args_list, [])
        sleep.assert_called_once_with(.1)

    def test_persistent_unknown_preserves_at_fixed_cleanup_deadline(self):
        guardian = self.guardian(deadline=100, cleanup_deadline=12)
        guardian.observer.observe.return_value = "unknown"
        clock = iter((10, 10, 10, 12))
        with mock.patch("d16_runtime.guardian.time.monotonic", side_effect=lambda: next(clock)), \
             mock.patch("d16_runtime.guardian.time.sleep"):
            with self.assertRaisesRegex(CustodyError, "unknown cleanup identity at deadline"):
                guardian.wait_gone("writer", 30)
        self.assertEqual(guardian.observer.observe.call_count, 1)
        self.assertEqual(guardian.observer.phase_deadline, 12)

    def test_matching_timeout_is_not_exit_evidence_and_deadline_is_cleanup_clamped(self):
        guardian = self.guardian(deadline=100, cleanup_deadline=10.5)
        guardian.observer.observe.return_value = "matching"
        clock = iter((10, 10, 10, 10.5))
        with mock.patch("d16_runtime.guardian.time.monotonic", side_effect=lambda: next(clock)), \
             mock.patch("d16_runtime.guardian.time.sleep"):
            self.assertFalse(guardian.wait_gone("owner", 60))
        self.assertEqual(guardian.observer.phase_deadline, 10.5)
        guardian.observer.observe.assert_called_once_with("owner")

    def test_protocol_error_is_immediate_and_never_retried(self):
        guardian = self.guardian(deadline=100)
        guardian.observer.observe.side_effect = CustodyError("helper protocol timeout")
        clock = iter((10, 10))
        with mock.patch("d16_runtime.guardian.time.monotonic", side_effect=lambda: next(clock)), \
             mock.patch("d16_runtime.guardian.time.sleep") as sleep:
            with self.assertRaisesRegex(CustodyError, "helper protocol timeout"):
                guardian.wait_gone("writer", 5)
        guardian.observer.observe.assert_called_once_with("writer")
        sleep.assert_not_called()

    def test_stop_never_dispatches_signal_after_unknown_observation_timeout(self):
        guardian = self.guardian(deadline=100, cleanup_deadline=50)
        guardian.observer.observe.return_value = "unknown"
        clock = iter((10, 10, 10, 12))
        with mock.patch("d16_runtime.guardian.time.monotonic", side_effect=lambda: next(clock)), \
             mock.patch("d16_runtime.guardian.time.sleep"):
            with self.assertRaisesRegex(CustodyError, "unknown cleanup identity at deadline"):
                guardian.stop("writer")
        guardian.observer.signal.assert_not_called()


if __name__ == "__main__":
    unittest.main()
