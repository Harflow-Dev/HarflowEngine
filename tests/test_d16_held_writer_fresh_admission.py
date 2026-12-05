"""Fake-only tests for one-shot held-writer fresh admission."""

import unittest
import json
import subprocess
from types import SimpleNamespace
from d16_runtime.held_writer_fresh_admission import FreshAdmission
from d16_runtime.held_writer_host_connect import Admission, HostConnect, Sampling, Interruption
from d16_runtime.held_writer_supervisor import Ready
from d16_runtime.held_writer_checkpoint import Projection
from d16_runtime.pid_trace_host import Refusal
from d16_runtime.pid_trace_kernel import argv as kernel_argv
from d16_runtime.pid_trace_observer import PS
from test_d16_held_writer_sampler_system import FakeChild, FakeSelector, TickClock, SamplerSystemFixture

BOOT = "12345678-1234-1234-1234-123456789abc"


def role(pid, parent, birth, path):
    return dict(pid=pid, ppid=parent, uid=503, start_seconds=birth,
                start_microseconds=1, boot=BOOT, executable=path)


class Guard:
    def __init__(self):
        self.original = None

    def check(self):
        if self.original is not None:
            raise self.original

    def call(self, function, *args, **kwargs):
        self.check()
        value = function(*args, **kwargs)
        self.check()
        return value


class FreshAdmissionTests(unittest.TestCase):
    def make_fresh_host(self, *, kernel_drift=False, census_drift=False,
                        input_fault=None, close_after_probe=False,
                        expire_after_archive=False):
        from d16_runtime.held_writer_owned_metadata_identity import (CensusObservation,
            MetadataKernelObservation)
        writer, fake = role(702, 701, 1002, "/opt/harflow/writer"), role(703, 701, 1003, "/opt/harflow/fake")
        supervisor = role(701, 1, 1001, "/opt/harflow/supervisor")
        pinned = dict(base="/private/synthetic-case", state_root="/private/synthetic-case/state",
            binding=dict(generation="a"*32, task="task_1", attempt="b"*32),
            roles=dict(writer=writer, fake=fake))
        fixture = SamplerSystemFixture()
        fixture.pinned, fixture.clock = pinned, TickClock()
        fixture.children, fixture.popen_calls, fixture.wait_calls = [], [], []
        fixture.records, fixture.kernel_reads, fixture.waits_per_pid = [], {}, {}
        def kernel_bytes(pid):
            count = fixture.kernel_reads.get(pid, 0)
            fixture.kernel_reads[pid] = count + 1
            birth = {702: 1002, 701: 1001}[pid]
            if kernel_drift and pid == 702 and count == 1:
                birth += 1
            return b"D16-KERNEL " + json.dumps(dict(pid=pid,
                parent=701 if pid == 702 else 1, uid=503, status=2,
                start_seconds=birth, start_microseconds=1, boot=BOOT),
                separators=(",", ":")).encode() + b"\n"
        fixture.kernel_bytes = kernel_bytes
        def ps_bytes():
            writer_parent = 999 if census_drift else 701
            return (f"702 {writer_parent} 503 {writer['executable']}\n"
                    f"701 1 503 {supervisor['executable']}\n").encode()
        fixture.ps_bytes = ps_bytes
        if input_fault == "partial": fixture.partial_write = True
        if input_fault == "interrupt": fixture.write_error = KeyboardInterrupt("fake input interruption")
        retained, recorded = [], []
        def popen(argv, **kwargs):
            child = FakeChild(900 + len(fixture.children), argv,
                              kwargs.get("stdin") == subprocess.PIPE)
            child.args = tuple(argv)
            fixture.children.append(child)
            fixture.popen_calls.append((tuple(argv), kwargs))
            return child
        def meta(child):
            return MetadataKernelObservation(child.pid, 701, 503, BOOT,
                2000+child.pid, 1, "bsdinfo-prereap", 5)
        def census(child):
            return CensusObservation(child.pid, 701, 503, 0, BOOT,
                2000+child.pid, 1, "live", 2)
        archive_deadline = {}
        def record(label, value):
            recorded.append((label, value))
            if expire_after_archive and label == "fresh-admission-evidence":
                fixture.clock.value = archive_deadline["value"]
        provider = FreshAdmission(pinned=pinned, supervisor=supervisor, boot=BOOT,
            kernel_reader="/private/bin/kernel-reader", popen=popen, original_type=FakeChild,
            waitpid=fixture.waitpid, selector_factory=lambda: FakeSelector(fixture),
            reader=fixture.read, set_blocking=lambda *_: None, writer=fixture.write,
            pause=lambda _: None, now_ns=fixture.clock, recorder=record,
            env={"PATH":"/usr/bin"}, metadata_query=meta, census_query=census,
            retain=retained.append)
        fixture.system = provider
        guard = Interruption()
        provider.bind_host(guard, fixture.clock, supervisor["pid"], BOOT)
        host = object.__new__(HostConnect)
        snapshot = SimpleNamespace(clean_ready=True, done=False, close_started_ns=None,
            close_reason=None, wait_status=None, stdout_eof=False, stderr_eof=False,
            faults=(), final_frame=None)
        keeper = SimpleNamespace(snapshot=snapshot)
        host.guard, host.keeper_now_ns = guard, fixture.clock
        host.now_ns, host.boot, host.base = guard.wrap(fixture.clock), BOOT, pinned["base"]
        host.supervisor_identity, host.require_raw_fresh_admission = supervisor, True
        host._raw_fresh_admission_mode = True
        host.admission, host._fresh_provider = Admission(provider, provider.probe), provider
        host.sampling = Sampling(SimpleNamespace(pinned=pinned), object())
        host.keeper = keeper
        host.token, host.admitted, host.first, host.fresh_attempted = object(), None, object(), False
        ready = Ready(120, host.token)
        if close_after_probe:
            class ClosingKeeper:
                reads = 0
                @property
                def snapshot(inner):
                    inner.reads += 1
                    return SimpleNamespace(
                        clean_ready=False, done=True, close_started_ns=1, close_reason="closed",
                        wait_status=0, stdout_eof=True, stderr_eof=True, faults=(), final_frame=None)
            host.keeper = ClosingKeeper()
        deadline = fixture.clock.value + 10**9
        archive_deadline["value"] = deadline
        return host, snapshot, ready, fixture, provider, retained, recorded, deadline

    def make_provider(self, **changes):
        writer = role(40, 30, 8, "/app/writer")
        fake = role(41, 30, 8, "/app/fake")
        pinned = dict(base="/scratch/d16", state_root="/scratch/d16/state",
                      roles=dict(writer=writer, fake=fake),
                      binding=dict(generation="g", task="t", attempt="a"))
        supervisor = role(30, 1, 7, "/app/supervisor")
        ports = dict(kernel_reader="/tmp/kernel", popen=lambda *a, **k: None,
            original_type=object, waitpid=lambda *a: (0, 0),
            selector_factory=lambda: None, reader=lambda *a: b"",
            set_blocking=lambda *a: None, writer=lambda *a: 0,
            pause=lambda *a: None, now_ns=lambda: 1, recorder=lambda *a: None,
            env={}, metadata_query=lambda child: None, census_query=lambda child: None,
            retain=lambda child: None)
        ports.update({key: value for key, value in changes.items()
                      if key not in ("pinned", "supervisor", "boot")})
        pinned = changes.get("pinned", pinned)
        supervisor = changes.get("supervisor", supervisor)
        return FreshAdmission(pinned=pinned, supervisor=supervisor, boot=BOOT, **ports), pinned, supervisor, ports

    def test_closed_enrollment_admits_only_two_distinct_uid503_subjects(self):
        provider, _, _, _ = self.make_provider()
        provider.bind_host(Guard(), provider._options["now_ns"], 30, BOOT)
        self.assertEqual(provider.allowed_pids, {30, 40})
        self.assertEqual(set(provider.expected), {"writer", "supervisor"})

    def test_rejects_duplicate_subject_pid_before_any_capture(self):
        provider, pinned, supervisor, ports = self.make_provider(
            supervisor=role(40, 1, 7, "/app/supervisor"))
        with self.assertRaises(Refusal):
            provider._initialize(pinned=pinned, supervisor=supervisor, boot=BOOT,
                **{k: v for k, v in provider._options.items() if k not in ("pinned", "supervisor", "boot")},
                guard=Guard())
        self.assertEqual(provider.acquisitions, [])

    def test_binding_is_one_shot_and_rejects_substituted_clock_or_parent(self):
        provider, _, supervisor, ports = self.make_provider()
        guard = Guard()
        with self.assertRaises(Refusal):
            provider.bind_host(guard, lambda: 1, supervisor["pid"], BOOT)
        self.assertIsNone(provider.registry)
        provider, _, supervisor, ports = self.make_provider()
        provider.bind_host(guard, ports["now_ns"], supervisor["pid"], BOOT)
        provider.binding_check(guard, ports["now_ns"], supervisor["pid"], BOOT)
        with self.assertRaises(Refusal):
            provider.binding_check(guard, lambda: 1, supervisor["pid"], BOOT)
        with self.assertRaises(Refusal):
            provider.bind_host(guard, ports["now_ns"], supervisor["pid"], BOOT)

    def test_probe_consumes_use_before_refusing_changed_subjects(self):
        provider, pinned, supervisor, ports = self.make_provider()
        guard = Guard()
        provider.bind_host(guard, ports["now_ns"], supervisor["pid"], BOOT)
        changed = dict(pinned)
        changed["base"] = "/different"
        with self.assertRaises(Refusal):
            provider.probe(pinned, supervisor, 1)
        self.assertTrue(provider.used)
        self.assertEqual(provider.acquisitions, [])
        with self.assertRaises(Refusal):
            provider.probe(pinned, supervisor, 100)

    def test_host_opt_in_requires_exact_provider_and_bound_probe(self):
        provider, _, _, _ = self.make_provider()
        with self.assertRaises(Exception):
            HostConnect(base="/scratch", nonce="a"*32, boot=BOOT,
                observer_sha256="b"*64, supervisor_identity=dict(pid=30),
                spawn_factory=lambda *a: None, keeper_options=dict(waitpid=lambda *a: (0,0)),
                ready_directory_fd=9, recorder_directory_fd=10,
                ready_directory=dict(device=1,inode=1), recorder_directory=dict(device=1,inode=2),
                filesystem=object(), sampler_factory=lambda *a: None,
                admission=Admission(provider, lambda *a: {}), collector_factory=lambda *a: None,
                now_ns=lambda: 1, park=lambda *a: None, recorder=lambda *a: None,
                require_raw_fresh_admission=True)
        self.assertIsNone(provider.registry)

    def test_host_fresh_gate_uses_five_fixed_captures_and_owned_raw_receipts(self):
        from d16_runtime.held_writer_owned_metadata_identity import (
            CensusObservation, MetadataKernelObservation)
        writer, fake = role(702, 701, 1002, "/opt/harflow/writer"), role(703, 701, 1003, "/opt/harflow/fake")
        supervisor = role(701, 1, 1001, "/opt/harflow/supervisor")
        pinned = dict(base="/private/synthetic-case", state_root="/private/synthetic-case/state",
            binding=dict(generation="a"*32, task="task_1", attempt="b"*32),
            roles=dict(writer=writer, fake=fake))
        fixture = SamplerSystemFixture()
        fixture.pinned, fixture.clock = pinned, TickClock()
        fixture.children, fixture.popen_calls, fixture.wait_calls = [], [], []
        fixture.records, fixture.kernel_reads, fixture.waits_per_pid = [], {}, {}
        fixture.kernel_bytes = lambda pid: b"D16-KERNEL " + json.dumps(dict(
            pid=pid, parent=supervisor["pid"] if pid == 702 else 1, uid=503, status=2,
            start_seconds={702: 1002, 701: 1001}[pid], start_microseconds=1,
            boot=BOOT), separators=(",", ":")).encode() + b"\n"
        fixture.ps_bytes = lambda: (f"702 701 503 {writer['executable']}\n"
                                    f"701 1 503 {supervisor['executable']}\n").encode()
        retained, recorded = [], []
        def popen(argv, **kwargs):
            child = FakeChild(900 + len(fixture.children), argv,
                              kwargs.get("stdin") == subprocess.PIPE)
            child.args = tuple(argv)
            fixture.children.append(child)
            fixture.popen_calls.append((tuple(argv), kwargs))
            return child
        def meta(child):
            return MetadataKernelObservation(child.pid, 701, 503, BOOT,
                2000 + child.pid, 1, "bsdinfo-prereap", 5)
        def census(child):
            return CensusObservation(child.pid, 701, 503, 0, BOOT,
                2000 + child.pid, 1, "live", 2)
        provider = FreshAdmission(pinned=pinned, supervisor=supervisor, boot=BOOT,
            kernel_reader="/private/bin/kernel-reader", popen=popen, original_type=FakeChild,
            waitpid=fixture.waitpid, selector_factory=lambda: FakeSelector(fixture),
            reader=fixture.read, set_blocking=lambda *_: None, writer=fixture.write,
            pause=lambda _: None, now_ns=fixture.clock,
            recorder=lambda label, value: recorded.append((label, value)), env={"PATH":"/usr/bin"},
            metadata_query=meta, census_query=census, retain=retained.append)
        fixture.system = provider
        guard = Interruption()
        provider.bind_host(guard, fixture.clock, supervisor["pid"], BOOT)
        host = object.__new__(HostConnect)
        snapshot = SimpleNamespace(clean_ready=True, done=False, close_started_ns=None,
            close_reason=None, wait_status=None, stdout_eof=False, stderr_eof=False,
            faults=(), final_frame=None)
        host.guard, host.keeper_now_ns = guard, fixture.clock
        host.now_ns, host.boot, host.base = guard.wrap(fixture.clock), BOOT, pinned["base"]
        host.supervisor_identity, host.require_raw_fresh_admission = supervisor, True
        host._raw_fresh_admission_mode = True
        host.admission, host._fresh_provider = Admission(provider, provider.probe), provider
        host.sampling = Sampling(SimpleNamespace(pinned=pinned), object())
        host.keeper = SimpleNamespace(snapshot=snapshot)
        host.token, host.admitted, host.first, host.fresh_attempted = object(), None, object(), False
        ready = Ready(120, host.token)

        self.assertTrue(host.fresh_gate(snapshot, ready, fixture.clock.value + 10**9))
        kargv = tuple(kernel_argv("/private/bin/kernel-reader"))
        self.assertEqual([argv for argv, _ in fixture.popen_calls],
            [kargv, kargv, tuple(PS), kargv, kargv])
        self.assertEqual([child.input_data for child in retained],
                         [b"702\n", b"701\n", None, b"702\n", b"701\n"])
        evidence = provider.evidence()["originals"]["roles"]
        self.assertEqual(fixture.wait_calls, [(child.pid, 1) for child in retained])
        for receipt in evidence.values():
            self.assertEqual(receipt["raw_wait"], (receipt["pid"], 0))
            self.assertEqual(receipt["eof"], {"stdout": True, "stderr": True})
        labels = [label for label, _ in recorded]
        self.assertEqual(labels.count("fresh-admission-original-raw"), 5)
        self.assertLess(max(i for i, label in enumerate(labels)
                            if label == "fresh-admission-original-raw"),
                        labels.index("fresh-admission-evidence"))
        self.assertEqual(host.admitted["writer"]["path"], writer["executable"])

    def test_changed_kernel_bookend_and_census_subject_refuse_without_admission(self):
        for fault in ("kernel_drift", "census_drift"):
            options = {fault: True}
            host, snapshot, ready, fixture, provider, retained, _, deadline = self.make_fresh_host(**options)
            with self.subTest(fault=fault), self.assertRaises(Refusal):
                host.fresh_gate(snapshot, ready, deadline)
            self.assertIsNone(host.admitted)
            self.assertTrue(provider.blocked)
            self.assertEqual(len(retained), 5)

    def test_partial_and_interrupted_kernel_input_retain_open_original_without_wait_or_retry(self):
        for fault in ("partial", "interrupt"):
            host, snapshot, ready, fixture, provider, retained, _, deadline = self.make_fresh_host(input_fault=fault)
            with self.subTest(fault=fault):
                expected = KeyboardInterrupt if fault == "interrupt" else Refusal
                with self.assertRaises(expected):
                    host.fresh_gate(snapshot, ready, deadline)
                self.assertEqual(len(retained), 1)
                self.assertFalse(retained[0].stdin.closed)
                self.assertEqual(fixture.wait_calls, [])
                self.assertEqual(len(fixture.popen_calls), 1)
                self.assertTrue(provider.blocked)
                self.assertIsNone(host.admitted)

    def test_keeper_close_after_successful_probe_refuses_positive_admission(self):
        host, snapshot, ready, fixture, provider, retained, recorded, deadline = self.make_fresh_host(
            close_after_probe=True)
        with self.assertRaises(Exception):
            host.fresh_gate(snapshot, ready, deadline)
        self.assertEqual(len(retained), 5)
        self.assertIn("fresh-admission-evidence", [label for label, _ in recorded])
        self.assertIsNone(host.admitted)

    def test_deadline_expiry_after_archival_refuses_before_positive_admission(self):
        host, snapshot, ready, fixture, provider, retained, recorded, deadline = self.make_fresh_host(
            expire_after_archive=True)
        with self.assertRaises(Refusal):
            host.fresh_gate(snapshot, ready, deadline)
        self.assertEqual(len(retained), 5)
        labels = [label for label, _ in recorded]
        self.assertIn("fresh-admission-evidence", labels)
        self.assertIsNone(host.admitted)


if __name__ == "__main__":
    unittest.main()
