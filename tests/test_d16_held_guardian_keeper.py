"""Mock-only edge coverage for the injected held-guardian pipe keeper."""
import unittest
from unittest import mock

from d16_runtime.held_guardian_keeper import Keeper, NS


NONCE = "a" * 32
DIGEST = "b" * 64
BIRTH = 100_000_000_000


class Fixture:
    def __init__(self, stdout=(), stderr=(), *, now=BIRTH, start=None):
        self.now = now
        self.start = BIRTH - 10 if start is None else start
        self.close_advance_ns = 0
        self.inputs = {"stdout": list(stdout), "stderr": list(stderr)}
        self.reads = []
        self.closes = []
        self.waits = []
        self.parks = []
        self.stop = False
        self.close_error = None
        self.child, self.stdin = object(), object()
        self.stdout, self.stderr = object(), object()
        self.keeper = Keeper(
            self.child, self.stdin, self.stdout, self.stderr,
            nonce=NONCE, spawn_start_ns=self.start, spawn_complete_ns=BIRTH,
            now_ns=lambda: self.now, read=self.read, close_stdin=self.close,
            wait_child=self.wait, park=self.park,
            stop_requested=lambda: self.stop,
        )

    def read(self, pipe, limit):
        self.reads.append((pipe, limit))
        key = "stdout" if pipe is self.stdout else "stderr"
        queue = self.inputs[key]
        if queue:
            value = queue.pop(0)
            if isinstance(value, tuple):
                data, self.now = value
                return data
            return value
        return None

    def close(self, stream):
        self.closes.append(stream)
        self.now += self.close_advance_ns
        if self.close_error:
            raise self.close_error

    def wait(self, child, timeout):
        self.waits.append((child, timeout))
        return self.wait_result if hasattr(self, "wait_result") else None

    def park(self, timeout):
        self.parks.append(timeout)

    def step(self):
        return self.keeper.step()


def ready(stamp=BIRTH):
    return f"D16-HELD-READY {NONCE} {stamp} {DIGEST}\n".encode()


def final():
    return f"D16-HELD-FINAL {NONCE} {DIGEST}\n".encode()


class HeldGuardianKeeperTests(unittest.TestCase):
    def test_ready_arms_only_before_close_and_stop_closes_once(self):
        fx = Fixture(stdout=(ready(), None), stderr=(None, None))
        snap = fx.step()
        self.assertEqual(snap.ready_frame, ready())
        self.assertEqual(snap.ready_received_ns, BIRTH)
        self.assertTrue(snap.clean_ready)
        self.assertEqual(snap.close_reason, None)
        fx.stop = True
        snap = fx.step()
        self.assertEqual(snap.close_reason, "requested")
        self.assertEqual(snap.close_started_ns, BIRTH)
        self.assertEqual(fx.closes, [fx.stdin])
        fx.stop = True
        fx.step()
        self.assertEqual(fx.closes, [fx.stdin])

    def test_ready_read_returning_after_no_ready_deadline_cannot_arm(self):
        late = BIRTH + 36 * NS + 1
        fx = Fixture(stdout=((ready(), late),), stderr=(None,))
        # The pre-read deadline check is still in time; the completed line is not.
        snap = fx.step()
        self.assertEqual(snap.ready_frame, ready())
        self.assertIsNone(snap.ready_ns)
        self.assertEqual(snap.close_reason, "malformed")
        self.assertIn("ready_invalid", snap.faults)
        self.assertFalse(snap.clean_ready)
        self.assertEqual(fx.closes, [fx.stdin])
        self.assertEqual(fx.reads[0], (fx.stdout, 4096))

    def test_ready_at_inclusive_no_ready_deadline_is_admitted(self):
        deadline = BIRTH + 36 * NS
        fx = Fixture(stdout=((ready(deadline), deadline),), stderr=(None,))
        snap = fx.step()
        self.assertEqual(snap.ready_received_ns, deadline)
        self.assertEqual(snap.ready_ns, deadline)
        self.assertTrue(snap.clean_ready)
        self.assertIsNone(snap.close_reason)

    def test_stale_ready_and_stop_before_arm_cannot_arm_timer(self):
        stamp = BIRTH - 70 * NS
        fx = Fixture(start=stamp - NS, stdout=((ready(stamp), BIRTH),), stderr=(None,))
        snap = fx.step()
        self.assertEqual(snap.ready_frame, ready(stamp))
        self.assertEqual(snap.close_reason, "malformed")
        self.assertIsNone(snap.ready_ns)
        self.assertIn("ready_invalid", snap.faults)

        stopped = Fixture(stdout=(ready(),), stderr=(None,))
        stopped.stop = True
        snap = stopped.step()
        self.assertEqual(snap.close_reason, "requested")
        self.assertEqual(snap.ready_frame, ready())
        self.assertIsNone(snap.ready_ns)
        self.assertIn("ready_invalid", snap.faults)
        self.assertEqual(stopped.closes, [stopped.stdin])

    def test_no_ready_timeout_is_inclusive_plus_one_ns(self):
        fx = Fixture(stdout=(None,), stderr=(None,))
        fx.now = BIRTH + 36 * NS
        self.assertIsNone(fx.step().close_reason)
        fx.now += 1
        snap = fx.step()
        self.assertEqual(snap.close_reason, "no_ready")
        self.assertEqual(fx.closes, [fx.stdin])

    def test_arm_deadline_uses_integer_ns_and_caps_park_at_50ms(self):
        fx = Fixture(stdout=(ready(), None), stderr=(None, None))
        fx.step()
        self.assertLessEqual(fx.parks[-1], .05)
        fx.now = BIRTH + 69_900_000_000 - 1
        snap = fx.step()
        self.assertIsNone(snap.close_reason)
        fx.now += 1
        snap = fx.step()
        self.assertEqual(snap.close_reason, "deadline_after_arm")
        self.assertEqual(len(fx.closes), 1)

    def test_wait_is_bounded_and_not_attempted_until_both_actual_eofs(self):
        fx = Fixture(stdout=(b"",), stderr=(None, b""))
        fx.step()
        self.assertTrue(fx.keeper.snapshot.stdout_eof)
        self.assertFalse(fx.keeper.snapshot.stderr_eof)
        self.assertEqual(fx.waits, [])
        self.assertLessEqual(fx.parks[-1], .05)
        snap = fx.step()
        self.assertTrue(snap.stdout_eof)
        self.assertTrue(snap.stderr_eof)
        self.assertEqual(len(fx.waits), 1)
        self.assertLessEqual(fx.waits[0][1], .05)
        fx.step()
        self.assertEqual(len(fx.waits), 2)
        self.assertTrue(all(timeout <= .05 for _, timeout in fx.waits))

    def test_original_wait_status_is_recorded_once(self):
        fx = Fixture(stdout=(b"",), stderr=(b"",))
        fx.wait_result = 23
        snap = fx.step()
        self.assertTrue(snap.stdout_eof and snap.stderr_eof)
        self.assertEqual(snap.wait_status, 23)
        self.assertTrue(snap.done)
        self.assertEqual(fx.waits, [(fx.child, fx.waits[0][1])])
        fx.step()
        self.assertEqual(len(fx.waits), 1)

    def test_close_completion_after_70_and_90_second_limits_is_adverse(self):
        for delay, expected in ((70 * NS + 1, "close_completed_late"),
                                (90 * NS + 1, "internal_gate_could_expire_first")):
            with self.subTest(delay=delay):
                fx = Fixture(stdout=(ready(), None), stderr=(None, None))
                fx.step()
                fx.now = BIRTH + 69_900_000_000
                fx.close_advance_ns = delay - 69_900_000_000
                snap = fx.step()
                self.assertEqual(snap.close_reason, "deadline_after_arm")
                self.assertEqual(snap.close_completed_ns, BIRTH + delay)
                self.assertIn(expected, snap.faults)
                self.assertEqual(fx.closes, [fx.stdin])

    def test_invalid_clock_is_sticky_and_does_not_recover_from_later_value(self):
        fx = Fixture(stdout=(None,), stderr=(None,))
        clock_values = iter((BIRTH, None, BIRTH + 1))
        fx.keeper._now = lambda: next(clock_values)
        snap = fx.step()
        self.assertEqual(snap.close_reason, "clock_invalid")
        self.assertIn("clock_invalid", snap.faults)
        self.assertIn("close_timing_unknown", snap.faults)
        reads = list(fx.reads)
        self.assertIsNone(fx.keeper._clock())
        self.assertEqual(fx.step(), snap)
        self.assertEqual(fx.reads, reads)
        self.assertEqual(fx.closes, [fx.stdin])

    def test_ready_and_malformed_in_same_turn_preserves_adverse_raw_bytes(self):
        malformed = b"unexpected\n"
        fx = Fixture(stdout=(ready() + malformed,), stderr=(None,))
        snap = fx.step()
        self.assertEqual(snap.stdout, ready() + malformed)
        self.assertEqual(snap.ready_frame, ready())
        self.assertEqual(snap.close_reason, "malformed")
        self.assertIn("malformed", snap.faults)
        self.assertFalse(snap.clean_ready)
        self.assertEqual(len(fx.closes), 1)

    def test_overlong_physical_line_cannot_impersonate_final_across_chunks(self):
        fx = Fixture(stdout=(b"A" * 300, final()), stderr=(None, None))
        fx.step()
        snap = fx.step()
        self.assertIsNone(snap.final_frame)
        self.assertIn("line_overflow", snap.faults)
        self.assertEqual(snap.pending, b"")

        subsequent = Fixture(stdout=(b"A" * 300, final(), final()),
                             stderr=(None, None, None))
        subsequent.step()
        subsequent.step()
        snap = subsequent.step()
        self.assertEqual(snap.final_frame, final())
        self.assertEqual(snap.close_reason, "overflow")

    def test_duplicate_ready_wrong_nonce_and_partial_frame_eof_are_adverse(self):
        duplicate = Fixture(stdout=(ready(), ready()), stderr=(None, None))
        duplicate.step()
        snap = duplicate.step()
        self.assertEqual(snap.ready_frame, ready())
        self.assertEqual(snap.close_reason, "malformed")
        self.assertIn("malformed", snap.faults)

        after_final = Fixture(stdout=(final(), ready()), stderr=(None, None))
        after_final.step()
        snap = after_final.step()
        self.assertEqual(snap.final_frame, final())
        self.assertIsNone(snap.ready_frame)
        self.assertIn("malformed", snap.faults)

        wrong_nonce = f"D16-HELD-READY {'c' * 32} {BIRTH} {DIGEST}\n".encode()
        wrong = Fixture(stdout=(wrong_nonce,), stderr=(None,))
        snap = wrong.step()
        self.assertIsNone(snap.ready_frame)
        self.assertEqual(snap.close_reason, "malformed")

        partial = Fixture(stdout=(b"D16-HELD-READY ", b""), stderr=(None, None))
        partial.step()
        snap = partial.step()
        self.assertTrue(snap.stdout_eof)
        self.assertIn("partial_frame_eof", snap.faults)
        self.assertIsNone(snap.ready_frame)

    def test_final_only_is_early_and_missing_final_does_not_invent_outcome(self):
        only_final = Fixture(stdout=(final(),), stderr=(None,))
        snap = only_final.step()
        self.assertEqual(snap.final_frame, final())
        self.assertEqual(snap.close_reason, "early_final")
        self.assertIn("early_final", snap.faults)

        missing = Fixture(stdout=(b"",), stderr=(b"",))
        missing.step()
        snap = missing.step()
        self.assertTrue(snap.stdout_eof and snap.stderr_eof)
        self.assertIsNone(snap.final_frame)
        self.assertIn("missing_final", snap.faults)
        self.assertIsNone(snap.wait_status)

    def test_final_before_close_is_adverse_but_final_after_close_is_retained(self):
        early = Fixture(stdout=(ready(), final()), stderr=(None, None))
        early.step()
        snap = early.step()
        self.assertEqual(snap.final_frame, final())
        self.assertEqual(snap.close_reason, "early_final")
        self.assertFalse(snap.clean_ready)

        after = Fixture(stdout=(ready(), final()), stderr=(None, None))
        after.step()
        after.stop = True
        after.step()
        snap = after.step()
        self.assertEqual(snap.close_reason, "requested")
        self.assertEqual(snap.final_frame, final())
        self.assertEqual(len(after.closes), 1)

    def test_close_error_is_recorded_and_never_retried(self):
        fx = Fixture()
        fx.close_error = OSError("closed pipe")
        fx.close_advance_ns = 7
        snap = fx.keeper.setup_failed()
        self.assertEqual(snap.close_reason, "setup_failure")
        self.assertEqual(snap.close_error, "OSError")
        self.assertEqual(snap.close_error_ns, BIRTH + 7)
        self.assertIsNone(snap.close_completed_ns)
        self.assertIn("close_error", snap.faults)
        self.assertEqual(fx.closes, [fx.stdin])
        fx.stop = True
        fx.step()
        self.assertEqual(fx.closes, [fx.stdin])

    def test_capture_caps_and_frozen_snapshot_preserve_original_custody(self):
        fx = Fixture(stdout=(b"x" * 4096,) * 5,
                     stderr=(b"z" * 4096,) * 17)
        initial = fx.keeper.snapshot
        self.assertIsNone(initial.close_reason)
        self.assertEqual(initial.stdout, b"")
        snap = fx.step()
        self.assertIsNot(snap, initial)
        self.assertEqual(snap.stdout, b"x" * 4096)
        self.assertIn("line_overflow", snap.faults)
        self.assertEqual(snap.close_reason, "overflow")
        for _ in range(16):
            fx.step()
        snap = fx.keeper.snapshot
        self.assertLessEqual(len(snap.stdout), 16 * 1024)
        self.assertLessEqual(len(snap.stderr), 64 * 1024)
        self.assertIn("stdout_overflow", snap.faults)
        self.assertIn("stderr_overflow", snap.faults)
        self.assertEqual(len(snap.stdout), 16 * 1024)
        self.assertEqual(len(snap.stderr), 64 * 1024)
        self.assertEqual(fx.closes, [fx.stdin])
        self.assertTrue(all(pipe in (fx.stdout, fx.stderr) and limit == 4096
                            for pipe, limit in fx.reads))

    def test_final_and_dual_eof_receipt_times_follow_actual_reads(self):
        fx = Fixture(stdout=(ready(), final(), b""), stderr=(None, b"", b""))
        tick = [BIRTH]
        def now():
            tick[0] += 1
            return tick[0]
        fx.keeper._now = now
        first = fx.step()
        self.assertEqual(first.ready_frame, ready())
        fx.stop = True
        second = fx.step()
        self.assertEqual(second.final_frame, final())
        self.assertIsNotNone(second.final_received_ns)
        self.assertTrue(second.stderr_eof)
        self.assertIsNotNone(second.stderr_eof_ns)
        third = fx.step()
        self.assertTrue(third.stdout_eof and third.stderr_eof)
        self.assertIsNotNone(third.stdout_eof_ns)
        self.assertLess(second.final_received_ns, third.stdout_eof_ns)
        self.assertEqual(third.stderr_eof_ns, second.stderr_eof_ns)

    def test_zero_read_eof_survives_invalid_clock_without_invented_timestamp(self):
        fx = Fixture(stdout=(b"",), stderr=(None,))
        values = iter((BIRTH, None))
        fx.keeper._now = lambda: next(values)
        snap = fx.step()
        self.assertTrue(snap.stdout_eof)
        self.assertIsNone(snap.stdout_eof_ns)
        self.assertIn("clock_invalid", snap.faults)
        self.assertTrue(snap.done)
        self.assertEqual(fx.reads[0], (fx.stdout, 4096))


if __name__ == "__main__":
    unittest.main()
