"""Fake-only tests for opt-in collector original receipts."""

import os
import subprocess
import unittest
from types import SimpleNamespace

from d16_runtime.held_writer_collector import CapturedTransport
from d16_runtime.held_writer_collector_original_receipts import OriginalReceiptTransport
from d16_runtime.held_writer_native_wait import NativeWait
from d16_runtime.pid_trace_host import Refusal


class Pipe:
    def __init__(self, fd):
        self.fd = fd
        self.closed = False

    def fileno(self):
        return self.fd

    def close(self):
        self.closed = True


class Process:
    def __init__(self, pid, *, control=False):
        self.pid = pid
        self.stdin = Pipe(pid * 10) if control else None
        self.stdout = Pipe(pid * 10 + 1)
        self.stderr = Pipe(pid * 10 + 2)
        self.returncode = None


class Selector:
    def __init__(self, *, ready=True):
        self.ready = ready
        self.registered = {}

    def register(self, stream, _events, data):
        self.registered[stream] = SimpleNamespace(fileobj=stream, data=data)

    def unregister(self, stream):
        self.registered.pop(stream)

    def select(self, _timeout):
        if not self.ready:
            return []
        return [(key, 1) for key in tuple(self.registered.values())]


class IncreasingNanoseconds:
    def __init__(self, start=100):
        self.value = start
        self.fail_next = False

    def __call__(self):
        self.value += 1
        if self.fail_next:
            self.fail_next = False
            raise Refusal("injected clock failure")
        return self.value


class OriginalReceiptTransportTests(unittest.TestCase):
    def make_transport(self, *, reader, popen=None, waitpid=None,
                       wait_recorder=None, now_ns=None, selector=None,
                       journal=None):
        made = []

        def spawn(_argv, *, stdin, **_kwargs):
            child = Process(600 + len(made), control=stdin is subprocess.PIPE)
            made.append(child)
            return child

        def factory(child):
            return NativeWait(
                child,
                original_type=Process,
                waitpid=waitpid or (lambda pid, _flags: (pid, 0)),
                now_ns=lambda: 1000,
                park=lambda _seconds: None,
                recorder=wait_recorder or (lambda *_: None),
            )

        kwargs = dict(
            popen=popen or spawn,
            selector_factory=selector or (lambda: Selector()),
            clock=lambda: 1.0,
            reader=reader,
            set_blocking=lambda *_: None,
            writer=lambda _fd, data: len(data),
            pause=lambda _seconds: None,
            journal=journal or (lambda _row: None),
            raw_sink=None,
            now_ns=now_ns or IncreasingNanoseconds(),
            native_wait_factory=factory,
        )
        config = {"cwd": "/scratch", "env": {}, "metadata_argv": [("/bin/fake",)]}
        return OriginalReceiptTransport(config, **kwargs), made

    @staticmethod
    def queue_reader(values):
        pending = {fd: list(parts) for fd, parts in values.items()}

        def read(fd, _count):
            items = pending.setdefault(fd, [])
            if not items:
                raise BlockingIOError()
            value = items.pop(0)
            if isinstance(value, BaseException):
                raise value
            return value

        return read

    def test_metadata_receipt_keeps_exact_wait_and_read_zero_before_later_pipe_eof(self):
        now_ns = IncreasingNanoseconds()
        pending = {}

        def read(fd, _count):
            values = pending.setdefault(fd, [])
            if not values:
                raise BlockingIOError()
            return values.pop(0)

        transport, made = self.make_transport(reader=read, now_ns=now_ns)
        # Metadata creates one original through its normal entry point. The
        # selector pumps the matching raw wait before it reads either stream.
        child = None

        def spawn(_argv, *, stdin, **_kwargs):
            nonlocal child
            child = Process(610, control=stdin is subprocess.PIPE)
            pending[child.stdout.fd] = [b"metadata\n", b""]
            pending[child.stderr.fd] = [b""]
            return child

        transport.popen = spawn
        output = transport.metadata(("/bin/fake",), deadline=10.0)
        self.assertEqual(output, b"metadata\n")
        receipt = transport.receipts()["roles"]["metadata_1"]
        self.assertEqual(receipt["raw_wait"], (610, 0))
        self.assertEqual(receipt["returncode"], 0)
        self.assertTrue(receipt["wait_ns"] < receipt["eof_ns"]["stdout"])
        self.assertEqual(receipt["eof"], {"stdout": True, "stderr": True})
        self.assertEqual(made, [])

    def test_nonbyte_read_refuses_without_inventing_eof_while_would_block_stays_pending(self):
        for value, should_raise in ((None, True), (b"", False), (BlockingIOError(), False)):
            with self.subTest(value=value):
                values = {6211: [value]}
                transport, _ = self.make_transport(reader=self.queue_reader(values))
                child = Process(621)
                transport.popen = lambda *_a, **_k: child
                transport._start("metadata_1", ("/bin/fake",))
                if should_raise:
                    with self.assertRaises(Refusal):
                        transport._read("metadata_1", "stdout", child.stdout)
                else:
                    transport._read("metadata_1", "stdout", child.stdout)
                receipt = transport.receipts()["roles"]["metadata_1"]
                if value == b"":
                    self.assertTrue(receipt["eof"]["stdout"])
                    self.assertIn("stdout", receipt["eof_ns"])
                else:
                    self.assertFalse(receipt["eof"]["stdout"])
                    self.assertNotIn("stdout", receipt["eof_ns"])

    def test_raw_matching_wait_survives_wait_recorder_failure(self):
        def fail_record(*_args):
            raise Refusal("recorder unavailable")

        transport, _ = self.make_transport(reader=lambda *_: BlockingIOError(),
                                           wait_recorder=fail_record)
        child = Process(630)
        transport.popen = lambda *_a, **_k: child
        transport._start("metadata_1", ("/bin/fake",))
        self.assertEqual(transport.waits()["metadata_1"], None)
        receipt = transport.receipts()["roles"]["metadata_1"]
        self.assertEqual(receipt["raw_wait"], (630, 0))
        self.assertEqual(receipt["returncode"], 0)
        self.assertIsNone(receipt["wait_ns"])
        self.assertIn("native_wait_or_timing_unknown", receipt["uncertainty"])
        self.assertIn("metadata_1", transport.wait_uncertain)
        self.assertEqual(transport.retained_originals["metadata_1"], child)

    def test_zero_pid_pending_wait_is_not_receipted_before_matching_terminal_wait(self):
        child = Process(635)
        results = iter(((0, 0), (635, 0)))
        observed = []

        def waitpid(pid, flags):
            observed.append((pid, flags))
            return next(results)

        transport, _ = self.make_transport(reader=lambda *_: BlockingIOError(),
                                           waitpid=waitpid)
        transport.popen = lambda *_a, **_k: child
        transport._start("metadata_1", ("/bin/fake",))

        self.assertIsNone(transport.waits()["metadata_1"])
        pending = transport.receipts()["roles"]["metadata_1"]
        self.assertIsNone(pending["raw_wait"])
        self.assertIsNone(pending["returncode"])
        self.assertIsNone(pending["wait_ns"])

        self.assertEqual(transport.waits()["metadata_1"], 0)
        terminal = transport.receipts()["roles"]["metadata_1"]
        self.assertEqual(terminal["raw_wait"], (635, 0))
        self.assertEqual(terminal["returncode"], 0)
        self.assertIsNotNone(terminal["wait_ns"])
        self.assertEqual(observed, [(635, os.WNOHANG), (635, os.WNOHANG)])

    def test_nonindependent_pipes_refuse_before_setup_and_retain_acquired_original(self):
        for layout in ("shared_stream", "shared_descriptor"):
            with self.subTest(layout=layout):
                child = Process(636)
                if layout == "shared_stream":
                    child.stderr = child.stdout
                else:
                    child.stderr = Pipe(child.stdout.fd)
                transport, _ = self.make_transport(
                    reader=lambda *_: BlockingIOError())
                setup_calls = []
                transport._setup = lambda role: setup_calls.append(role)
                transport.popen = lambda *_a, **_k: child

                with self.assertRaises(Refusal):
                    transport._start("metadata_1", ("/bin/fake",))

                self.assertIs(transport.retained_originals["metadata_1"], child)
                self.assertIn("metadata_1", transport.registry)
                self.assertTrue(transport.acquisition_unknown)
                self.assertEqual(setup_calls, [])

    def test_eof_clock_failure_preserves_observed_zero_length_and_existing_raw_wait(self):
        now_ns = IncreasingNanoseconds()
        transport, _ = self.make_transport(reader=lambda *_: b"", now_ns=now_ns)
        child = Process(640)
        transport.popen = lambda *_a, **_k: child
        transport._start("metadata_1", ("/bin/fake",))
        transport.waits()
        now_ns.fail_next = True
        with self.assertRaises(Refusal):
            transport._read("metadata_1", "stdout", child.stdout)
        receipt = transport.receipts()["roles"]["metadata_1"]
        self.assertEqual(receipt["raw_wait"], (640, 0))
        self.assertTrue(receipt["eof"]["stdout"])
        self.assertNotIn("stdout", receipt["eof_ns"])
        self.assertIn("read_or_timing_unknown", receipt["uncertainty"])

    def test_wrong_waiter_origin_is_retained_and_possible_effect_blocks_another_start(self):
        children = []

        def spawn(_argv, *, stdin, **_kwargs):
            child = Process(650 + len(children), control=stdin is subprocess.PIPE)
            children.append(child)
            return child

        transport, _ = self.make_transport(reader=lambda *_: BlockingIOError(), popen=spawn)

        def wrong_factory(child):
            decoy = Process(child.pid + 100)
            return NativeWait(decoy, original_type=Process,
                waitpid=lambda pid, _flags: (pid, 0), now_ns=lambda: 1000,
                park=lambda _seconds: None, recorder=lambda *_: None)

        transport._wait_factory = wrong_factory
        with self.assertRaises(Refusal):
            transport._start("metadata_1", ("/bin/fake",))
        self.assertTrue(transport.acquisition_unknown)
        self.assertIs(transport.retained_originals["metadata_1"], children[0])
        self.assertIn("acquisition_or_waiter_unknown",
                      transport.receipts()["roles"]["metadata_1"]["uncertainty"])
        with self.assertRaises(Refusal):
            transport._start("metadata_2", ("/bin/fake",))
        self.assertEqual(len(children), 1)

    def test_trace_and_metadata_keep_distinct_original_receipts(self):
        pending = {}
        children = []

        def spawn(argv, *, stdin, **_kwargs):
            child = Process(680 + len(children), control=stdin is subprocess.PIPE)
            children.append((tuple(argv), child))
            pending[child.stdout.fd] = [b"out", b""]
            pending[child.stderr.fd] = [b"",]
            return child

        transport, _ = self.make_transport(reader=self.queue_reader(pending), popen=spawn)
        prefix = ("/usr/bin/sudo", "-n", "/usr/bin/fs_usage", "-w", "-t", "5")
        transport._start("trace", (*prefix, "700"))
        transport._start("metadata_1", ("/bin/fake",))
        transport.waits()
        for role, child in (("trace", children[0][1]),
                            ("metadata_1", children[1][1])):
            transport._read(role, "stdout", child.stdout)
            transport._read(role, "stderr", child.stderr)
        receipts = transport.receipts()["roles"]
        self.assertEqual(set(receipts), {"trace", "metadata_1"})
        self.assertEqual(receipts["trace"]["raw_wait"], (680, 0))
        self.assertEqual(receipts["metadata_1"]["raw_wait"], (681, 0))
        self.assertIsNot(transport.retained_originals["trace"],
                         transport.retained_originals["metadata_1"])
        self.assertIsNot(transport.retained_waiters["trace"],
                         transport.retained_waiters["metadata_1"])

    def test_possible_effect_spawn_failure_stays_unknown_and_does_not_retry(self):
        attempts = []

        def uncertain_spawn(*_args, **_kwargs):
            attempts.append("called")
            raise OSError("spawn disposition unknown")

        transport, _ = self.make_transport(reader=lambda *_: BlockingIOError(), popen=uncertain_spawn)
        with self.assertRaises(OSError):
            transport._start("metadata_1", ("/bin/fake",))
        self.assertTrue(transport.acquisition_unknown)
        with self.assertRaises(Refusal):
            transport._start("metadata_2", ("/bin/fake",))
        self.assertEqual(attempts, ["called"])

    def test_read_failure_does_not_erase_later_exact_original_wait(self):
        transport, _ = self.make_transport(reader=lambda *_: None)
        child = Process(690)
        transport.popen = lambda *_a, **_k: child
        transport._start("metadata_1", ("/bin/fake",))
        with self.assertRaises(Refusal):
            transport._read("metadata_1", "stdout", child.stdout)
        self.assertEqual(transport.waits()["metadata_1"], 0)
        receipt = transport.receipts()["roles"]["metadata_1"]
        self.assertEqual(receipt["raw_wait"], (690, 0))
        self.assertFalse(receipt["eof"]["stdout"])
        self.assertIn("read_or_timing_unknown", receipt["uncertainty"])

    def test_unconfigured_captured_transport_keeps_its_existing_wait_shape(self):
        popen_children = []

        def spawn(_argv, **kwargs):
            child = Process(670 + len(popen_children), control=kwargs["stdin"] is subprocess.PIPE)
            popen_children.append(child)
            return child

        legacy = CapturedTransport(
            {"cwd": "/scratch", "env": {}}, popen=spawn,
            selector_factory=lambda: Selector(), clock=lambda: 1.0,
            reader=lambda *_: BlockingIOError(), set_blocking=lambda *_: None,
            writer=lambda _fd, data: len(data), pause=lambda _s: None,
            journal=lambda _row: None, raw_sink=None,
            original_waiter=lambda child: 0, now_ns=lambda: 1000,
        )
        legacy._start("metadata_1", ("/bin/fake",))
        self.assertEqual(legacy.waits()["metadata_1"], 0)
        self.assertNotIn("raw_wait", legacy.registry["metadata_1"])
        self.assertEqual(legacy.registry["metadata_1"]["wait"], 0)


if __name__ == "__main__":
    unittest.main()
