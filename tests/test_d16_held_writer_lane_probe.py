"""Fake-only tests for the strict held-writer build probe."""

import subprocess
import unittest
from types import SimpleNamespace

from d16_runtime.held_writer_lane import Probe
from d16_runtime.held_writer_lane_probe import (
    ARGV, CWD, StrictBuildProbe, parse_result,
)
from d16_runtime.held_writer_native_wait import NativeWait
from d16_runtime.held_writer_owned_transport import OwnedCapture
from d16_runtime.policy import CustodyError


class Original:
    def __init__(self, pid, stdin, stdout, stderr):
        self.pid, self.stdin, self.stdout, self.stderr = pid, stdin, stdout, stderr
        self.returncode = None


class FakeSelector:
    def __init__(self, streams, *, failure=None, fail_after=0):
        self.streams, self.failure, self.fail_after = streams, failure, fail_after
        self.calls, self.registered = [], {}

    def register(self, stream, events, label):
        self.registered[stream] = label

    def select(self, timeout):
        self.calls.append(timeout)
        if self.failure is not None and len(self.calls) > self.fail_after:
            raise self.failure
        return [(SimpleNamespace(fileobj=stream, data=label), 1)
                for stream, label in self.registered.items()]

    def unregister(self, stream):
        del self.registered[stream]


class CaptureHarness:
    def __init__(self, stdout=b"700\n", stderr=b"", *, selector_error=None,
                 wait_status=0, popen_error=None, retain_error=None, selector_fail_after=0,
                 clock_step=1):
        self.events, self.instances, self.popen_calls = [], [], []
        self.stdin, self.out, self.err = object(), object(), object()
        self.output = {self.out: bytearray(stdout), self.err: bytearray(stderr)}
        self.selector_error, self.wait_status = selector_error, wait_status
        self.popen_error, self.retain_error = popen_error, retain_error
        self.selector_fail_after = selector_fail_after
        self.clock_step = clock_step
        self.clock_value = 100

    def now_ns(self):
        self.clock_value += self.clock_step
        return self.clock_value

    def read(self, stream, _count):
        self.events.append(("read", stream))
        if self.output[stream]:
            data = bytes(self.output[stream])
            self.output[stream].clear()
            return data
        return b""

    def make_capture(self):
        original_box = []
        def popen(argv, **kwargs):
            self.events.append(("popen", argv, kwargs))
            self.popen_calls.append((argv, kwargs))
            if self.popen_error is not None: raise self.popen_error
            original = Original(700, kwargs["stdin"], self.out, self.err)
            original_box.append(original)
            return original
        def retain(original):
            self.events.append(("retain", original))
            if self.retain_error is not None: raise self.retain_error
        def native_wait(original):
            return NativeWait(original, original_type=Original,
                waitpid=lambda pid, flags: ((0, 0) if self.wait_status is None
                    else (pid, self.wait_status)), now_ns=self.now_ns,
                park=lambda _seconds: None, recorder=lambda *_: None)
        selector = FakeSelector((self.out, self.err), failure=self.selector_error,
                                fail_after=self.selector_fail_after)
        capture = OwnedCapture(popen=popen, original_type=Original, retain=retain,
            unknown_acquisition=lambda original: self.events.append(("unknown", original)),
            native_wait_factory=native_wait, selector_factory=lambda: selector,
            set_nonblocking=lambda stream: self.events.append(("nonblock", stream)),
            raw_read=self.read, now_ns=self.now_ns, park=lambda _seconds: None,
            pipe_token=object(), max_stream_bytes=16384, read_size=16384,
            selection_quantum_ns=10_000_000)
        self.instances.append((capture, selector, original_box))
        return capture

    def probe(self, *, open_value="ok", close_value=None, audit=None):
        def open_stdin():
            self.events.append(("open_stdin",))
            if isinstance(open_value, BaseException): raise open_value
            return self.stdin if open_value == "ok" else open_value
        def close_stdin(value):
            self.events.append(("close_stdin", value))
            if isinstance(close_value, BaseException): raise close_value
            return close_value
        return StrictBuildProbe(capture_factory=self.make_capture, open_stdin=open_stdin,
            close_stdin=close_stdin, audit=audit or (lambda _receipt: None),
            now_ns=self.now_ns, budget_ns=1_000_000_000)


class LaneProbeTests(unittest.TestCase):
    def test_parser_accepts_only_exact_idle_and_canonical_busy_receipts(self):
        self.assertEqual(parse_result(b"", b"", (12, 0x0100), 12, 1), (Probe.IDLE, ()))
        self.assertEqual(parse_result(b"1\n2147483647\n", b"", (12, 0), 12, 0),
                         (Probe.BUSY, (1, 2147483647)))
        invalid = (
            (b"", b"", (12, 0), 12, 0), (b"12", b"", (12, 0), 12, 0),
            (b"01\n", b"", (12, 0), 12, 0), (b"0\n", b"", (12, 0), 12, 0),
            (b"+1\n", b"", (12, 0), 12, 0), (b"1\r\n", b"", (12, 0), 12, 0),
            (b"1\n1\n", b"", (12, 0), 12, 0),
            (b"2147483648\n", b"", (12, 0), 12, 0),
            (b"1\n", b"noise", (12, 0), 12, 0), (b"", b"", (12, 0), 12, 1),
            (b"", b"", (13, 0), 12, 0), (b"", b"", (12, 9), 12, 0),
            (b"", b"", (12, 0x0100), 12, 0), (b"1\n", b"", (12, 0x0100), 12, 1),
            (b"1\n" * 1025, b"", (12, 0), 12, 0),
        )
        for args in invalid:
            with self.subTest(args=args[:3]):
                self.assertEqual(parse_result(*args), (Probe.UNKNOWN, ()))

    def test_real_owned_capture_and_native_wait_produce_pinned_busy_receipt(self):
        h = CaptureHarness(stdout=b"44\n700\n")
        probe = h.probe()
        receipt = probe.sample()
        self.assertEqual((receipt.state, receipt.pids), (Probe.BUSY, (44, 700)))
        self.assertTrue(receipt.settled and receipt.stdout_eof and receipt.stderr_eof)
        self.assertIs(receipt.capture, h.instances[0][0])
        self.assertIs(receipt.original, receipt.native_wait.original)
        self.assertIs(receipt.capture.native_wait, receipt.native_wait)
        self.assertEqual(receipt.raw_wait, (700, 0))
        argv, kwargs = h.popen_calls[0]
        self.assertEqual(argv, ARGV)
        self.assertEqual(kwargs, {"cwd": CWD, "env": {"LC_ALL": "C"},
            "stdin": h.stdin, "stdout": h.instances[0][0]._pipe,
            "stderr": h.instances[0][0]._pipe, "close_fds": True,
            "pass_fds": (), "bufsize": 0, "restore_signals": True})
        self.assertEqual(receipt.stdin, h.stdin)
        self.assertTrue(receipt.stdin_closed)
        self.assertEqual(probe.settled_sample_count, 1)

    def test_idle_receipt_requires_matching_native_normal_exit_one(self):
        h = CaptureHarness(stdout=b"", wait_status=0x0100)
        receipt = h.probe().sample()
        self.assertEqual((receipt.state, receipt.pids, receipt.raw_wait),
                         (Probe.IDLE, (), (700, 0x0100)))
        self.assertTrue(receipt.settled and receipt.stdout_eof and receipt.stderr_eof)

    def test_unknown_receipt_latches_after_close_failure_or_preacquisition_failure(self):
        for open_value, close_value in (("ok", OSError("close unconfirmed")),
                                        (None, None),
                                        (OSError("stdin unavailable"), None)):
            with self.subTest(open_value=open_value, close_value=close_value):
                h = CaptureHarness()
                probe = h.probe(open_value=open_value, close_value=close_value)
                first = probe.sample()
                self.assertEqual(first.state, Probe.UNKNOWN)
                self.assertEqual(probe.sample(), first)
                self.assertEqual(probe.settled_sample_count, 0)
                has_stdin = open_value == "ok"
                self.assertEqual(len(h.popen_calls), 0 if not has_stdin else 1)
                self.assertEqual(len(h.instances), 1)
                if open_value == "ok":
                    self.assertIsNotNone(first.original)
                    self.assertFalse(first.settled)

    def test_audit_precedes_new_capture_and_audit_failure_stops_sampling(self):
        h = CaptureHarness(stdout=b"2\n")
        audited = []
        def audit(receipt):
            audited.append(receipt)
            h.events.append(("audit", receipt))
            return True
        probe = h.probe(audit=audit)
        first = probe.sample()
        h.output = {h.out: bytearray(b"3\n"), h.err: bytearray()}
        second = probe.sample()
        self.assertEqual((first.pids, second.pids), ((2,), (3,)))
        self.assertIs(audited[0], first)
        names = [e[0] for e in h.events]
        popen_indexes = [i for i, name in enumerate(names) if name == "popen"]
        self.assertEqual(len(popen_indexes), 2)
        self.assertLess(names.index("audit"), popen_indexes[1])

        h = CaptureHarness(stdout=b"2\n")
        audit_error = OSError("audit failed")
        probe = h.probe(audit=lambda _receipt: (_ for _ in ()).throw(audit_error))
        first = probe.sample()
        second = probe.sample()
        self.assertEqual(first.state, Probe.BUSY)
        self.assertEqual(second.state, Probe.UNKNOWN)
        self.assertEqual(second.reason, "audit-OSError")
        self.assertIs(second.primary_error, audit_error)
        self.assertIsNone(second.secondary_error)
        self.assertIs(second.capture, first.capture)
        self.assertIs(second.original, first.original)
        self.assertEqual(second.stdout, first.stdout)
        self.assertEqual(second.pids, ())
        self.assertEqual(second.raw_wait, first.raw_wait)
        self.assertEqual(len(h.popen_calls), 1)
        self.assertEqual(probe.sample(), second)

    def test_audit_requires_positive_ack_before_discard_and_unknown_is_sticky(self):
        h = CaptureHarness(stdout=b"2\n")
        probe = h.probe(audit=lambda _receipt: None)
        first = probe.sample()
        second = probe.sample()
        self.assertEqual(first.state, Probe.BUSY)
        self.assertEqual(second.state, Probe.UNKNOWN)
        self.assertEqual(second.reason, "audit-unconfirmed")
        self.assertEqual(len(h.popen_calls), 1)
        self.assertEqual(probe.sample(), second)

    def test_original_interrupt_survives_close_failure_and_is_retained_unknown(self):
        interruption = KeyboardInterrupt("probe acquisition interrupted")
        close_error = OSError("stdin close uncertain")
        h = CaptureHarness(popen_error=interruption)
        probe = h.probe(close_value=close_error)
        with self.assertRaises(KeyboardInterrupt) as raised:
            probe.sample()
        self.assertIs(raised.exception, interruption)
        self.assertIsNotNone(probe.current)
        self.assertEqual(probe.current.state, Probe.UNKNOWN)
        self.assertEqual(probe.current.reason, "KeyboardInterrupt")
        self.assertIs(probe.current.primary_error, interruption)
        self.assertIs(probe.current.secondary_error, close_error)
        self.assertEqual(len(h.popen_calls), 1)
        self.assertEqual(probe.sample(), probe.current)

    def test_audit_interruption_is_preserved_after_unknown_receipt_is_latched(self):
        h = CaptureHarness(stdout=b"2\n")
        first = h.probe().sample()
        interruption = KeyboardInterrupt("audit interrupted")
        probe = h.probe(audit=lambda _receipt: (_ for _ in ()).throw(interruption))
        # Restore the actual settled predecessor into a sampler with the same audit
        # policy without replaying its capture.
        probe.current = first
        with self.assertRaises(KeyboardInterrupt) as raised:
            probe.sample()
        self.assertIs(raised.exception, interruption)
        self.assertEqual(probe.current.state, Probe.UNKNOWN)
        self.assertIs(probe.current.primary_error, interruption)
        self.assertIsNone(probe.current.secondary_error)
        self.assertIs(probe.current.capture, first.capture)
        self.assertIs(probe.current.original, first.original)
        self.assertEqual(probe.current.stdout, first.stdout)
        self.assertEqual(probe.current.raw_wait, first.raw_wait)
        self.assertEqual(len(h.popen_calls), 1)

    def test_partial_unknown_capture_retains_original_bytes_without_retry(self):
        h = CaptureHarness(stdout=b"9\n", selector_error=OSError("selector failed"),
                           selector_fail_after=1)
        receipt = h.probe().sample()
        self.assertEqual(receipt.state, Probe.UNKNOWN)
        self.assertIsNotNone(receipt.original)
        self.assertEqual(receipt.stdout, b"9\n")
        self.assertTrue(receipt.stderr_eof)
        self.assertFalse(receipt.stdout_eof)
        self.assertFalse(receipt.settled)
        self.assertEqual(len(h.popen_calls), 1)
        self.assertIs(receipt.capture.original, receipt.original)

    def test_receipt_failure_keeps_pending_capture_and_rethrows_first_interrupt(self):
        first = KeyboardInterrupt("drain interrupted")
        second = KeyboardInterrupt("receipt interrupted")
        h = CaptureHarness(selector_error=first)
        probe = h.probe()
        probe._receipt = lambda *_args: (_ for _ in ()).throw(second)
        with self.assertRaises(KeyboardInterrupt) as raised:
            probe.sample()
        self.assertIs(raised.exception, first)
        self.assertIsNotNone(probe.current)
        self.assertEqual(probe.current.state, Probe.UNKNOWN)
        self.assertEqual(probe.current.reason, "receipt-unavailable")
        self.assertIs(probe.current.primary_error, first)
        self.assertIs(probe.current.receipt_error, second)
        self.assertIs(probe.current.capture, probe.pending_capture)
        self.assertIs(probe.current.original, probe.pending_capture.original)
        self.assertIs(probe.current.stdin, probe.pending_stdin)
        self.assertIs(probe.pending_primary_error, first)
        self.assertIs(probe.pending_receipt_error, second)
        self.assertEqual(probe.sample(), probe.current)
        self.assertEqual(len(h.popen_calls), 1)

    def test_pending_native_wait_at_deadline_is_unknown_with_raw_wait_preserved(self):
        h = CaptureHarness(stdout=b"10\n", wait_status=None, clock_step=100_000_000)
        receipt = h.probe().sample()
        self.assertEqual(receipt.state, Probe.UNKNOWN)
        self.assertEqual(receipt.pids, ())
        self.assertIsNotNone(receipt.original)
        self.assertEqual(receipt.raw_wait, (0, 0))
        self.assertIsNone(receipt.native_wait.returncode)
        self.assertIsNone(receipt.capture.observed_returncode)
        self.assertFalse(receipt.settled)
        self.assertEqual(receipt.stdout, b"10\n")
        self.assertEqual(len(h.popen_calls), 1)


if __name__ == "__main__":
    unittest.main()
