"""Fake-only tests for the original collector to held-trace adapter."""
from copy import deepcopy
import subprocess
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from d16_runtime.held_writer_checkpoint import Projection
from d16_runtime.held_writer_collector import Collector
from d16_runtime.held_writer_collector_original_receipts import OriginalReceiptTransport
from d16_runtime.held_writer_collector import CapturedTransport
from d16_runtime.held_writer_held_trace_binding import HeldTraceBinding
from d16_runtime.held_writer_host_connect import HostConnect
from d16_runtime.held_writer_native_wait import NativeWait
from d16_runtime.held_writer_supervisor import Ready
from d16_runtime.held_writer_trace_row import adopt
from d16_runtime.policy import CustodyError
from test_d16_held_writer_trace_row import TRACE_SHA, fixture as row_fixture


class HeldTraceBindingTests(unittest.TestCase):
    class Pipe:
        def __init__(self, fd): self.fd = fd
        def fileno(self): return self.fd
        def close(self): pass

    class Child:
        def __init__(self, pid):
            self.pid, self.returncode, self.stdin = pid, None, None
            self.stdout, self.stderr = HeldTraceBindingTests.Pipe(pid * 2), HeldTraceBindingTests.Pipe(pid * 2 + 1)

    class Selector:
        def __init__(self): self.rows = {}
        def register(self, stream, _events, data): self.rows[stream] = SimpleNamespace(fileobj=stream, data=data)
        def unregister(self, stream): self.rows.pop(stream)
        def select(self, _timeout): return [(row, 1) for row in tuple(self.rows.values())]

    def make_binding(self):
        host_tests = __import__("test_d16_held_writer_host_connect", fromlist=["HostConnectTests"])
        host = host_tests.HostConnectTests().make_host()
        host.supervisor_identity["pid"] = 456
        binding = HeldTraceBinding(wall_reader=lambda: (1_797_000_000_000_000, 0),
                                   tracer_sha256=TRACE_SHA)
        capture, inputs = row_fixture()
        pre = deepcopy(inputs.pre_capture)
        post = deepcopy(inputs.post_capture)
        expected = adopt(capture, inputs).checkpoints
        pre_projection, post_projection = expected.pre, expected.post

        class Clock:
            value = 4_500_000_000
            def __call__(self):
                self.value += 1000
                return self.value
        clock = Clock()
        child = self.Child(capture.original_pid)
        chunks = {child.stdout.fd: [capture.stdout, b""], child.stderr.fd: [capture.stderr, b""]}
        def reader(fd, _count): return chunks[fd].pop(0) if chunks[fd] else b""
        selector = self.Selector()
        def wait_factory(original):
            return NativeWait(original, original_type=self.Child,
                waitpid=lambda pid, _flags: (pid, 0), now_ns=clock,
                park=lambda _delay: None, recorder=lambda *_args: None)
        options = dict(popen=lambda *_args, **_kwargs: child,
            selector_factory=lambda: selector, clock=lambda: 4.0,
            reader=reader, set_blocking=lambda *_args: None,
            writer=lambda _fd, data: len(data), pause=lambda _delay: None,
            journal=lambda *_args: None, raw_sink=None, now_ns=clock,
            native_wait_factory=wait_factory)
        trace = OriginalReceiptTransport(dict(cwd="/scratch", env={},
            trace_prefix=capture.argv[:-1], metadata_argv=()), **options)
        collector = object.__new__(Collector)
        collector.trace, collector.chain, collector.start_ns, collector.ready_ns = (
            trace, list(capture.chain), 3_000_000_000,
            1_000_000_000)
        host.collector = None
        collector.bound, collector.settled = False, False
        host.samples = [(pre_projection, pre, {}), (post_projection, post, {})]
        host.sampling = SimpleNamespace(sampler=SimpleNamespace(pinned=deepcopy(inputs.pinned)))
        host.token, host.admitted = object(), None
        host.first = pre_projection
        host.admission = __import__("d16_runtime.held_writer_host_connect",
            fromlist=["Admission"]).Admission(object(), lambda pinned, supervisor, _deadline: {
                "writer": HostConnect._row(pinned["roles"]["writer"]),
                "supervisor": HostConnect._row(supervisor)})
        opened = host_tests.HostConnectTests.opened_snapshot(ready_ns=inputs.ready_ns)
        host.keeper = SimpleNamespace(snapshot=opened)
        def start(_host, *_args):
            trace._start("trace", capture.argv)
            trace._pump(20.0)
            trace._pump(20.0)
            _host.collector = collector
            return True
        def finish(_host, *_args):
            collector.bound = collector.settled = True
            return True
        with patch.object(HostConnect, "collector_start", start), \
             patch.object(HostConnect, "collector_finish", finish):
            binding.bind(host)
        binding._clock = iter((inputs.clock_before, inputs.clock_after)).__next__
        ports = binding.ports()
        self.assertTrue(ports.fresh_gate(host.keeper.snapshot, Ready(120, host.token), 900))
        with self.assertRaises(CustodyError):
            ports.fresh_gate(host.keeper.snapshot, Ready(120, host.token), 900)
        ports.collector_start(object(), 2_000_000_000)
        ports.collector_finish(8_000_000_000)
        host.keeper.snapshot = SimpleNamespace(**{**opened.__dict__,
            "close_started_ns": inputs.guard_close_start_ns,
            "close_completed_ns": inputs.close_completion_ns})
        binding._test_inputs = inputs
        binding._test_projections = (pre_projection, post_projection)
        return host, binding, capture, inputs

    def test_failed_fresh_gate_and_wall_observation_never_start_collector(self):
        for failure in ("fresh", "wall"):
            with self.subTest(failure=failure):
                host_tests = __import__("test_d16_held_writer_host_connect", fromlist=["HostConnectTests"])
                host = host_tests.HostConnectTests().make_host()
                host.token, host.admitted = object(), None
                host.keeper = SimpleNamespace(snapshot=host_tests.HostConnectTests.opened_snapshot())
                writer = dict(pid=42, ppid=30, uid=503, start_seconds=8,
                    start_microseconds=3, boot=host.boot, executable="/app/writer")
                host.first = Projection(121, 122, 1, (), b"first")
                host.sampling = SimpleNamespace(sampler=SimpleNamespace(pinned={"roles": {"writer": writer}}))
                probe = (lambda *_args: {"writer": {}, "supervisor": {}}) if failure == "fresh" else (
                    lambda pinned, supervisor, _deadline: {"writer": HostConnect._row(pinned["roles"]["writer"]),
                        "supervisor": HostConnect._row(supervisor)})
                admission_type = __import__("d16_runtime.held_writer_host_connect",
                    fromlist=["Admission"]).Admission
                host.admission = admission_type(object(), probe)
                wall = (lambda: (_ for _ in ()).throw(OSError("wall unavailable"))) if failure == "wall" else (
                    lambda: (1_797_000_000_000_000, 0))
                binding = HeldTraceBinding(wall_reader=wall, tracer_sha256=TRACE_SHA).bind(host)
                ports = binding.ports()
                with self.assertRaises((CustodyError, OSError)):
                    ports.fresh_gate(host.keeper.snapshot, Ready(120, host.token), 900)
                with self.assertRaises(CustodyError):
                    ports.collector_start(object(), 1000)
                self.assertFalse(host.selector_used)
                self.assertTrue(binding.fresh_attempted)
                self.assertFalse(binding.fresh_accepted)

    def test_ports_pair_adopts_original_receipt_and_retains_source_evidence(self):
        _host, binding, capture, inputs = self.make_binding()
        ports = binding.ports()
        pre, post = binding._test_projections
        registered_eof = max(binding.collector.trace.registry["trace"]["eof_ns"].values())
        evidence = ports.pair(inputs.ready_ns, inputs.collector_start_ns,
            registered_eof,
            inputs.guard_close_start_ns, inputs.close_completion_ns, pre, post)
        self.assertEqual(evidence.pre, pre)
        self.assertEqual(evidence.post, post)
        self.assertEqual(binding.proof.stdout, capture.stdout)
        self.assertEqual(binding.proof.stderr, capture.stderr)
        self.assertEqual(binding.proof.raw_row, capture.stdout.splitlines(keepends=True)[0])
        receipt = binding.collector.trace.receipts()["roles"]["trace"]
        registered = binding.collector.trace.registry["trace"]
        self.assertLess(receipt["wait_ns"], registered["wait_ns"])
        for stream in ("stdout", "stderr"):
            self.assertLess(receipt["eof_ns"][stream], registered["eof_ns"][stream])
        with self.assertRaisesRegex(CustodyError, "held checkpoint timing"):
            binding.original_ports.pair(inputs.ready_ns, inputs.collector_start_ns,
                post.start_ns + 1, inputs.guard_close_start_ns,
                inputs.close_completion_ns, pre, post)
        with self.assertRaises(CustodyError):
            ports.pair(inputs.ready_ns, inputs.collector_start_ns,
                registered_eof,
                inputs.guard_close_start_ns, inputs.close_completion_ns, pre, post)

    def test_pair_rejects_replaced_projection_and_changed_retained_capture(self):
        for mutate in ("projection", "capture"):
            with self.subTest(mutate=mutate):
                host, binding, capture, inputs = self.make_binding()
                ports = binding.ports()
                pre, post = binding._test_projections
                registered_eof = max(binding.collector.trace.registry["trace"]["eof_ns"].values())
                if mutate == "projection":
                    host.samples[0] = (Projection(1, 2, 11, (), b"borrowed"),
                                       host.samples[0][1], {})
                else:
                    binding.collector.trace.raw["trace_stdout"][:] = b"substituted\n"
                with self.assertRaises(CustodyError):
                    ports.pair(inputs.ready_ns, inputs.collector_start_ns,
                        registered_eof,
                        inputs.guard_close_start_ns, inputs.close_completion_ns, pre, post)

    def test_pair_requires_original_eof_and_real_keeper_close_bounds(self):
        for mutation in ("eof", "keeper"):
            with self.subTest(mutation=mutation):
                host, binding, capture, inputs = self.make_binding()
                ports = binding.ports()
                pre, post = binding._test_projections
                registered_eof = max(binding.collector.trace.registry["trace"]["eof_ns"].values())
                if mutation == "eof":
                    receipt = binding.collector.trace.receipts()
                    receipt["roles"]["trace"]["eof"]["stdout"] = False
                    binding.collector.trace.receipts = lambda: receipt
                    reason = "original agreement"
                else:
                    host.keeper.snapshot.close_started_ns += 1
                    reason = "actual close bounds"
                with self.assertRaisesRegex(CustodyError, reason):
                    ports.pair(inputs.ready_ns, inputs.collector_start_ns,
                        registered_eof,
                        inputs.guard_close_start_ns, inputs.close_completion_ns, pre, post)

    def test_pair_rejects_original_receipt_timestamps_after_registered_callbacks(self):
        host, binding, _capture, inputs = self.make_binding()
        ports = binding.ports()
        trace = binding.collector.trace
        receipt = trace.receipts()
        raw = receipt["roles"]["trace"]
        registered = trace.registry["trace"]
        raw["wait_ns"] = registered["wait_ns"] + 1
        for stream in ("stdout", "stderr"):
            raw["eof_ns"][stream] = registered["eof_ns"][stream] + 1
        trace.receipts = lambda: receipt
        pre, post = binding._test_projections
        registered_eof = max(registered["eof_ns"].values())
        with self.assertRaises(CustodyError):
            ports.pair(inputs.ready_ns, inputs.collector_start_ns, registered_eof,
                inputs.guard_close_start_ns, inputs.close_completion_ns, pre, post)

    def test_pair_rejects_eof_argument_that_disagrees_with_registered_eof(self):
        _host, binding, _capture, inputs = self.make_binding()
        ports = binding.ports()
        registered_eof = max(binding.collector.trace.registry["trace"]["eof_ns"].values())
        pre, post = binding._test_projections
        with self.assertRaisesRegex(CustodyError, "registered EOF bound"):
            ports.pair(inputs.ready_ns, inputs.collector_start_ns, registered_eof - 1,
                inputs.guard_close_start_ns, inputs.close_completion_ns, pre, post)

    def test_pair_refuses_when_original_capture_has_no_eligible_opening(self):
        host, binding, _capture, inputs = self.make_binding()
        ports = binding.ports()
        binding.collector.trace.raw["trace_stdout"][:] = b""
        pre, post = binding._test_projections
        registered_eof = max(binding.collector.trace.registry["trace"]["eof_ns"].values())
        with self.assertRaises(CustodyError):
            ports.pair(inputs.ready_ns, inputs.collector_start_ns,
                registered_eof, inputs.guard_close_start_ns,
                inputs.close_completion_ns, pre, post)


if __name__ == "__main__":
    unittest.main()
