"""Retention regressions for inert PID-only calibration custody."""

import unittest
from unittest.mock import patch

from d16_runtime.pid_trace_calibration import Calibration
from d16_runtime.pid_trace_host import Framer, Refusal
from test_d16_pid_trace_calibration import (
    BOOT, FakeTransport, TARGET, TRACE_PID, identity,
)


class PreservationLoopSentinel(BaseException):
    """Bound mock-only preservation loops without asserting custody settled."""


class RetentionTransport(FakeTransport):
    """A finite injected transport whose originals settle only by observation."""

    def __init__(self, batches=()):
        super().__init__()
        self.batches = list(batches)
        self.pause_count = 0
        self.wait_failures = []
        self.pause_failures = []
        self.sample_failures = []
        self.sample_calls = 0
        self.observations = []
        self.settle_after = 3

    def poll(self, deadline):
        self.time.advance()
        if self.batches:
            return self.batches.pop(0)
        self.time.value = max(self.time.value, deadline)
        return []

    def sample(self, stage, deadline):
        self.samples.append(stage)
        self.sample_calls += 1
        if self.sample_failures:
            raise self.sample_failures.pop(0)
        if self.observations:
            return self.observations.pop(0)
        sample = dict(helper=identity(), chain=self.chain, boot=BOOT,
                      absent=[dict(self.chain[-1])], custody_complete=True,
                      helper_absent=identity())
        return sample

    def waits(self):
        if self.wait_failures:
            raise self.wait_failures.pop(0)
        if self.pause_count < self.settle_after:
            return dict(helper=None, trace=None)
        return dict(helper=0, trace=0)

    def pause(self, seconds):
        self.pause_count += 1
        if self.pause_count > 2000:
            raise PreservationLoopSentinel()
        self.time.advance(seconds)
        if self.pause_failures:
            raise self.pause_failures.pop(0)
        if self.pause_count >= self.settle_after:
            self.batches.append([
                dict(stream=name, eof=True)
                for name in ("helper_stdout", "helper_stderr", "trace_stdout", "trace_stderr")
            ])


def custody(calibration):
    calibration.helper = dict(pid=456)
    calibration.trace = dict(pid=TRACE_PID)
    calibration.before = dict(helper=identity(), boot=BOOT)
    calibration.tracers = calibration.io.chain


class RetentionTests(unittest.TestCase):
    def test_drain_keeps_all_batch_eofs_after_bad_report(self):
        batch = [
            dict(stream="helper_stdout", data=b"not-json\n"),
            dict(stream="helper_stdout", eof=True),
            dict(stream="helper_stderr", eof=True),
            dict(stream="trace_stdout", eof=True),
            dict(stream="trace_stderr", eof=True),
        ]
        transport = RetentionTransport([batch])
        calibration = Calibration(transport, clock=transport.time.monotonic,
                                  wall=transport.time.wall)
        custody(calibration)
        with self.assertRaises(ValueError):
            calibration.drain(20)
        self.assertTrue(all(stream.eof for stream in calibration.streams.values()))

    def test_drain_keeps_eofs_after_oversized_batch_and_byte_quantum(self):
        cases = (
            [dict(stream="trace_stdout", data=b"x") for _ in range(17)] +
            [dict(stream=name, eof=True) for name in calibration_streams()],
            [dict(stream="trace_stdout", data=b"x" * 4097)] +
            [dict(stream=name, eof=True) for name in calibration_streams()],
        )
        for batch in cases:
            with self.subTest(size=len(batch)):
                transport = RetentionTransport([batch])
                calibration = Calibration(transport, clock=transport.time.monotonic,
                                          wall=transport.time.wall)
                with self.assertRaises(Refusal):
                    calibration.drain(20)
                self.assertTrue(all(stream.eof for stream in calibration.streams.values()))

    def test_drain_retains_eof_after_framer_failure(self):
        transport = RetentionTransport([[
            dict(stream="trace_stderr", data=b"z" * 17),
            *[dict(stream=name, eof=True) for name in calibration_streams()],
        ]])
        calibration = Calibration(transport, clock=transport.time.monotonic,
                                  wall=transport.time.wall)
        calibration.streams["trace_stderr"] = Framer(byte_cap=4096, row_cap=2, line_cap=16)
        with self.assertRaises(Refusal):
            calibration.drain(20)
        self.assertTrue(all(stream.eof for stream in calibration.streams.values()))

    def test_preservation_continues_after_metadata_wait_and_pause_errors(self):
        transport = RetentionTransport()
        transport.wait_failures = [RuntimeError("wait transient")]
        transport.pause_failures = [RuntimeError("pause transient")]
        transport.sample_failures = [RuntimeError("sample transient")]
        calibration = Calibration(transport, clock=transport.time.monotonic,
                                  wall=transport.time.wall)
        custody(calibration)
        calibration.preserve(Refusal("injected"))
        self.assertGreaterEqual(transport.pause_count, transport.settle_after)
        self.assertTrue(all(stream.eof for stream in calibration.streams.values()))
        self.assertEqual(transport.waits(), dict(helper=0, trace=0))

    def test_repeated_retention_errors_and_timeline_are_bounded(self):
        transport = RetentionTransport()
        calibration = Calibration(transport, clock=transport.time.monotonic,
                                  wall=transport.time.wall)
        calibration.phase = "preservation"
        for _ in range(200):
            calibration.sample("retention", transport.time.monotonic() + 1)
        transport.wait_failures = [RuntimeError("alternating wait") if i % 2 else KeyboardInterrupt()
                                   for i in range(90)]
        transport.pause_failures = [RuntimeError("alternating pause") if i % 2 else KeyboardInterrupt()
                                    for i in range(90)]
        transport.sample_failures = [RuntimeError("alternating sample") if i % 2 else KeyboardInterrupt()
                                     for i in range(90)]
        custody(calibration)
        calibration.preserve(Refusal("injected"))
        self.assertLessEqual(len(calibration.timeline), 64)
        self.assertGreater(calibration.timeline_overflow, 0)
        self.assertLessEqual(len(calibration.retention_errors), 5)
        self.assertGreater(calibration.retention_error_overflow, 0)
        self.assertLessEqual(len(transport.journal_rows), 8)

    def test_failed_new_observation_cannot_reuse_prior_absence(self):
        class DelayedSampleFailure(RetentionTransport):
            def sample(self, stage, deadline):
                self.sample_calls += 1
                self.samples.append(stage)
                if self.sample_calls == 2:
                    raise RuntimeError("retention sample unavailable")
                return dict(helper=identity(), chain=self.chain, boot=BOOT,
                            absent=[dict(self.chain[-1])], custody_complete=True,
                            helper_absent=identity())

            def pause(self, seconds):
                self.pause_count += 1
                self.time.advance(1.1)
                if self.pause_count >= 1:
                    self.batches.append([
                        dict(stream=name, eof=True) for name in calibration_streams()
                    ])

        transport = DelayedSampleFailure()
        transport.settle_after = 1
        calibration = Calibration(transport, clock=transport.time.monotonic,
                                  wall=transport.time.wall)
        custody(calibration)
        calibration.preserve(Refusal("injected"))
        self.assertGreaterEqual(transport.sample_calls, 3)
        self.assertGreaterEqual(transport.pause_count, 2)

    def test_unresolved_tracer_retains_original_handles(self):
        class BoundedStop(BaseException):
            pass

        class UnresolvedTransport(RetentionTransport):
            def sample(self, stage, deadline):
                value = super().sample(stage, deadline)
                if stage == "retention":
                    value["absent"] = []
                return value

            def pause(self, seconds):
                super().pause(seconds)
                if self.pause_count == 4:
                    raise BoundedStop()

        transport = UnresolvedTransport()
        transport.settle_after = 99
        calibration = Calibration(transport, clock=transport.time.monotonic,
                                  wall=transport.time.wall)
        custody(calibration)
        with self.assertRaises(BoundedStop):
            calibration.preserve(Refusal("injected"))
        self.assertIsNone(transport.waits()["helper"])
        self.assertIsNone(transport.waits()["trace"])
        self.assertFalse(calibration.absence(calibration.after))

    def test_keyboard_interrupt_during_preservation_does_not_release_custody(self):
        transport = RetentionTransport()
        transport.sample_failures = [KeyboardInterrupt()]
        calibration = Calibration(transport, clock=transport.time.monotonic,
                                  wall=transport.time.wall)
        custody(calibration)
        calibration.preserve(Refusal("injected"))
        self.assertGreaterEqual(transport.pause_count, transport.settle_after)
        self.assertTrue(all(stream.eof for stream in calibration.streams.values()))

    def test_run_preserves_after_interrupt_and_uses_cached_final_waits(self):
        class SingleWaitTransport(FakeTransport):
            def __init__(self):
                super().__init__()
                self.wait_calls = 0

            def waits(self):
                self.wait_calls += 1
                if self.wait_calls > 200:
                    raise PreservationLoopSentinel()
                if getattr(self, "calibration", None) is not None and self.calibration.phase == "settled":
                    raise AssertionError("finalization must use cached waits")
                return dict(helper=0, trace=0)

            def sample(self, stage, deadline):
                value = super().sample(stage, deadline)
                if stage == "retention":
                    value["helper_absent"] = self.original_helper
                return value

        transport = SingleWaitTransport()
        calibration = Calibration(transport, clock=transport.time.monotonic,
                                  wall=transport.time.wall)
        transport.calibration = calibration
        with patch.object(calibration, "collect", side_effect=KeyboardInterrupt()):
            result = calibration.run(target=TARGET, marker="/private/tmp/case/marker", lease="/private/tmp/case/lease")
        self.assertGreater(transport.wait_calls, 0)
        self.assertEqual(result["settlement"]["direct_waits"], dict(helper=0, trace=0))
        self.assertEqual(result["verdict"], "fail")

    def test_post_poll_deadline_overrun_refuses(self):
        transport = RetentionTransport()
        calibration = Calibration(transport, clock=transport.time.monotonic,
                                  wall=transport.time.wall)
        calibration.origin = transport.time.monotonic()
        with patch.object(transport, "poll", side_effect=lambda deadline: (
                setattr(transport.time, "value", deadline + 0.01) or [])):
            with self.assertRaises(Refusal):
                calibration.collect()

    def test_missing_probe_retention_does_not_skip_queued_eof(self):
        transport = RetentionTransport([[
            dict(stream="helper_stdout", data=b'{"probe":"unexpected"}\n'),
            *[dict(stream=name, eof=True) for name in calibration_streams()],
        ]])
        calibration = Calibration(transport, clock=transport.time.monotonic,
                                  wall=transport.time.wall)
        custody(calibration)
        with self.assertRaises(Refusal):
            calibration.drain(20)
        self.assertTrue(all(stream.eof for stream in calibration.streams.values()))


def calibration_streams():
    return ("helper_stdout", "helper_stderr", "trace_stdout", "trace_stderr")


if __name__ == "__main__":
    unittest.main()
