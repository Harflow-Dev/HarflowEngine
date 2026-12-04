"""Mock-only tests for held-writer collector custody and capture."""

import unittest
from types import SimpleNamespace
from unittest import mock
import json

from d16_runtime.held_writer_collector import CapturedTransport, Collector, PREFIX
from d16_runtime.pid_trace_host import Refusal
from d16_runtime.pid_trace_kernel import argv as kernel_argv
from d16_runtime.pid_trace_observer import PS
from d16_runtime.pid_trace_observer import Observer
from d16_runtime import pid_trace_kernel


BOOT = "12345678-1234-4234-8234-123456789abc"


def identity(pid, ppid, uid, path, *, birth=(10, 2), boot=BOOT):
    return {"pid": pid, "ppid": ppid, "uid": uid, "birth": list(birth),
            "boot": boot, "path": path, "alive": True}


class Stream:
    def __init__(self, fd): self.fd, self.closed = fd, False
    def fileno(self): return self.fd
    def close(self): self.closed = True


class Child:
    def __init__(self, pid=600):
        self.pid, self.stdin = pid, None
        self.stdout, self.stderr = Stream(pid * 10 + 1), Stream(pid * 10 + 2)
        self.status = 0
    def poll(self): return self.status


class SharedClock:
    def __init__(self, value=100_123_456_789): self.value, self.script = value, []
    def __call__(self): return self.script.pop(0) if self.script else self.value
    def set_seconds(self, value): self.value = int(value * 1_000_000_000)


class SecondsView:
    def __init__(self, clock): self.clock = clock
    def __getitem__(self, _index): return self.clock.value / 1_000_000_000
    def __setitem__(self, _index, value): self.clock.set_seconds(value)


class Selector:
    def __init__(self, *, ready=False, observe=None):
        self.registered, self.ready, self.observe = {}, ready, observe
    def register(self, stream, _events, data):
        self.registered[stream] = SimpleNamespace(fileobj=stream, data=data)
    def unregister(self, stream): self.registered.pop(stream)
    def select(self, _timeout):
        if self.observe: self.observe()
        return [(key, 1) for key in tuple(self.registered.values())] if self.ready else []


def census_bytes(rows):
    return b"".join(f"{r['pid']} {r['ppid']} {r['uid']} {r.get('comm', r.get('path'))}\n".encode("ascii")
                    for r in rows)


def census_rows(identities):
    return [dict(pid=r["pid"], ppid=r["ppid"], uid=r["uid"], comm=r["path"])
            for r in identities]


def kernel_bytes(pid, parent, uid):
    value = {"pid": pid, "parent": parent, "uid": uid, "status": 1,
             "start_seconds": 100 + pid, "start_microseconds": 2, "boot": BOOT}
    return b"D16-KERNEL " + json.dumps(value, separators=(",", ":")).encode("ascii") + b"\n"


class FakeTransport(CapturedTransport):
    def __init__(self, config=None, *, popen=lambda *_a, **_k: Child(), clock=lambda: 100.0,
                 selector_factory=Selector, reader=lambda *_: b"", original_waiter=lambda _p: None,
                 now_ns=lambda: 100_123_456_789):
        super().__init__(config or {"cwd": "/case", "env": {}, "kernel_reader": "/pinned/kernel"},
            popen=popen, selector_factory=selector_factory, clock=clock, reader=reader,
            set_blocking=lambda *_: None, writer=lambda _fd, data: len(data), pause=lambda _s: None,
            journal=lambda _record: None, raw_sink=None, original_waiter=original_waiter,
            now_ns=now_ns)
        self.calls, self.custody, self.ps_rows, self.ps_payloads = [], True, [], []
        self.kernel_records = {}
        self.capture_calls = []

    def metadata(self, argv, deadline, *, input_data=None):
        self.metadata_serial += 1
        self.calls.append(("metadata", tuple(argv), input_data, deadline))
        if tuple(argv) == PS:
            return self.ps_payloads.pop(0) if self.ps_payloads else census_bytes(self.ps_rows)
        if tuple(argv) == tuple(kernel_argv(self.config["kernel_reader"])):
            pid = int(input_data.strip())
            if pid in self.kernel_records:
                r = self.kernel_records[pid]
                return kernel_bytes(r["pid"], r["ppid"], r["uid"])
            return kernel_bytes(pid, 0 if pid == 1 else 1, 0 if pid == 1 else 503)
        raise AssertionError((argv, input_data))

    def custody_settled(self): return self.custody


class FakeObserver:
    def __init__(self, rows=None, *, censuses=None):
        self.boot = None
        self.rows = list(rows or [])
        self.censuses = list(censuses or [])
        self.calls = []
    def _census(self, io, deadline):
        self.calls.append(("census", deadline))
        if self.censuses:
            rows = self.censuses.pop(0)
        else:
            rows = list(self.rows)
        io.meta.ps_rows = rows
        return rows
    def _identity(self, _io, row, _deadline):
        self.calls.append(("identity", row["pid"]))
        return dict(row)
    def _record(self, _io, row, _deadline):
        path = row.get("path", row.get("comm"))
        return identity(row["pid"], row["ppid"], row["uid"], path)


class CollectorTests(unittest.TestCase):
    def setUp(self):
        self.shared_clock = SharedClock()
        self.now_ns = self.shared_clock
        self.now = SecondsView(self.shared_clock)
        self.popen_calls = []
        self.waiter_calls = []
        self.wait_result = None
        def original_waiter(process):
            self.waiter_calls.append(process)
            return self.wait_result
        def popen(argv, **kwargs):
            self.popen_calls.append((tuple(argv), kwargs))
            child = Child()
            if kwargs.get("stdin") is not None and kwargs["stdin"] != -3:
                child.stdin = Stream(6000)
            return child
        self.popen = popen
        self.trace = CapturedTransport({"cwd": "/case", "env": {}, "trace_prefix": PREFIX},
            popen=popen, selector_factory=Selector, clock=lambda: self.now[0],
            reader=lambda _fd, _cap: b"", set_blocking=lambda *_: None,
            writer=lambda _fd, data: len(data), pause=lambda _s: None,
            journal=lambda _row: None, raw_sink=None, original_waiter=original_waiter,
            now_ns=self.now_ns)
        self.original_waiter = original_waiter
        self.meta = FakeTransport(clock=lambda: self.now[0], now_ns=self.now_ns)
        self.observer = FakeObserver()
        self.events = []
        self.collector = Collector(trace_io=self.trace, metadata_io=self.meta,
            observer=self.observer, clock=lambda: self.now[0], now_ns=self.now_ns,
            journal=self.events.append)

    def admission(self, *, ready_ns=None, boot=BOOT, writer=None, supervisor=None,
                  checkpoint=True, keeper_open=True, permission=True):
        writer = identity(503, 77, 503, "/Applications/Harflow/ctl") if writer is None else writer
        supervisor = identity(77, 1, 503, "/usr/bin/python3.13") if supervisor is None else supervisor
        case = "/private/case"
        return {"writer": writer, "supervisor": supervisor, "case": case, "boot": boot,
            "ready_ns": self.now_ns() if ready_ns is None else ready_ns,
            "checkpoint_ok": checkpoint, "keeper_open": keeper_open,
            "permission": {"case": case, "boot": boot,
                "writer_pid": writer.get("pid") if isinstance(writer, dict) else None}
                if permission else {"case": case, "boot": boot, "writer_pid": -1}}

    def bindable_chain(self):
        return [identity(77, 1, 503, "/usr/bin/python3.13"),
                identity(600, 77, 0, "/usr/bin/sudo"),
                identity(601, 600, 0, "/usr/bin/sudo"),
                identity(602, 601, 0, "/usr/bin/fs_usage")]

    def bind_with_real_observer(self, *, leaf_path="/usr/bin/fs_usage"):
        processes = [identity(77, 1, 503, "/usr/bin/python3.13", birth=(177, 2)),
                     identity(600, 77, 0, "/usr/bin/sudo", birth=(700, 2)),
                     identity(601, 600, 0, "/usr/bin/sudo", birth=(701, 2)),
                     identity(602, 601, 0, leaf_path, birth=(702, 2))]
        init = identity(1, 0, 0, "/sbin/launchd", birth=(101, 2))
        all_ids = [init, *processes]
        self.meta.ps_rows = census_rows(all_ids)
        self.meta.kernel_records = {r["pid"]: r for r in all_ids}
        observer = Observer({"target": "/private/case/writer"},
                            exactrecord_reader=pid_trace_kernel.read)
        self.collector = Collector(trace_io=self.trace, metadata_io=self.meta, observer=observer,
                                   clock=lambda: self.now[0], now_ns=self.now_ns,
                                   journal=self.events.append)
        admission = self.admission(writer=identity(503, 77, 503, "/Applications/Harflow/ctl",
                                                  birth=(603, 2)),
                                   supervisor=processes[0])
        self.collector.start(admission)
        return processes

    def prepare_trace(self):
        self.collector.start(self.admission())
        self.trace.registry["trace"]["process"].status = None

    def test_selection_uses_exact_original_writer_pid_and_one_creation_attempt(self):
        self.collector.start(self.admission())
        self.assertEqual(self.popen_calls[0][0], (*PREFIX, "503"))
        self.assertTrue(self.collector.attempted)
        self.assertTrue(self.collector.creation_attempted)
        self.assertTrue(self.collector.result().acquired)
        with self.assertRaisesRegex(Refusal, "one_shot"):
            self.collector.start(self.admission())
        self.assertEqual(len(self.popen_calls), 1)

    def test_exact_shared_nanosecond_receipts_preserve_submillisecond_values(self):
        self.prepare_trace()
        record = self.trace.registry["trace"]
        start = self.collector.start_ns
        self.assertEqual(self.collector.start_post_ns, start)
        self.assertEqual(start, 100_123_456_789)

        self.shared_clock.value = start + 17
        self.trace._read("trace", "stdout", record["process"].stdout)
        self.shared_clock.value += 23
        self.trace._read("trace", "stderr", record["process"].stderr)
        stdout_eof = start + 17
        stderr_eof = start + 40
        self.wait_result = 0
        self.shared_clock.value += 31
        self.trace.waits()
        self.assertEqual(record["eof_ns"], {"stdout": stdout_eof, "stderr": stderr_eof})
        self.assertEqual(record["wait_ns"], start + 71)
        result = self.collector.result()
        self.assertTrue(result.raw_valid)

    def test_ready_plus_thirty_boundary_refuses_before_any_spawn_call(self):
        ready = self.now_ns()
        admission = self.admission(ready_ns=ready)
        self.shared_clock.value = ready + 30_000_000_000
        with self.assertRaisesRegex(Refusal, "admission_time"):
            self.collector.start(admission)
        self.assertTrue(self.collector.attempted)
        self.assertFalse(self.collector.creation_attempted)
        self.assertEqual(self.popen_calls, [])
        self.assertFalse(self.trace.registry)

    def test_invalid_ns_timing_preserves_acquired_original_wait_without_raw_success(self):
        current = self.now_ns()
        self.shared_clock.script = [current, current, current + 5, current + 4]
        self.prepare_trace()
        record = self.trace.registry["trace"]
        record["eof"] = {"stdout": True, "stderr": True}
        self.wait_result = 0
        self.trace.waits()
        self.assertTrue(self.collector.result().acquired)
        self.assertEqual(record["wait"], 0)
        self.assertNotIn("wait_ns", record)
        self.assertEqual(self.trace.loss, "collector_ns_clock_invalid")
        result = self.collector.result()
        self.assertFalse(result.raw_valid)
        self.assertTrue(result.ready_adverse)
        evidence = json.loads(result.evidence_json)
        self.assertEqual(evidence["original"]["wait"], 0)

    def test_refusal_and_popen_failure_keep_attempt_distinction(self):
        with self.assertRaises(Refusal):
            self.collector.start(self.admission(keeper_open=False))
        result = self.collector.result()
        self.assertTrue(result.attempted)
        self.assertFalse(result.creation_attempted)
        self.assertFalse(result.acquired)
        evidence = __import__("json").loads(result.evidence_json)
        self.assertIn("preflight_refused_original_registry_absent", evidence["diagnostics"])
        self.assertEqual(self.popen_calls, [])

        self.setUp()
        self.trace.popen = mock.Mock(side_effect=OSError("injected create failure"))
        with self.assertRaises(OSError): self.collector.start(self.admission())
        result = self.collector.result()
        self.assertTrue(result.attempted)
        self.assertTrue(result.creation_attempted)
        self.assertFalse(result.acquired)

        self.setUp()
        self.trace.journal = lambda _row: (_ for _ in ()).throw(OSError("injected journal failure"))
        with self.assertRaises(OSError): self.collector.start(self.admission())
        result = self.collector.result()
        self.assertTrue(result.creation_attempted)
        self.assertTrue(result.acquired)
        self.assertIn("trace", self.trace.registry)

    def test_selection_rejects_wrong_boot_missing_identity_early_and_late(self):
        cases = (("boot", lambda: self.admission(boot="wrong-boot")),
                 ("missing", lambda: self.admission(writer={})),
                 ("early", lambda: self.admission(ready_ns=int((self.now[0] + 1) * 1e9))),
                 ("late", lambda: self.admission(ready_ns=int((self.now[0] - 30) * 1e9))))
        for label, make_admission in cases:
            with self.subTest(label=label):
                self.setUp()
                admission = make_admission()
                with self.assertRaises(Refusal): self.collector.start(admission)
                self.assertFalse(self.collector.creation_attempted)
                self.assertEqual(self.popen_calls, [])

    def test_metadata_is_closed_serial_and_services_trace_between_commands(self):
        self.prepare_trace()
        argv = kernel_argv("/pinned/kernel")
        self.assertIn(b'"pid":503',
                      self.collector.metadata(argv, 120.0, input_data=b"503\n"))
        with self.assertRaises(Refusal): self.collector.metadata(argv, 120.0, input_data=b"0503\n")
        with self.assertRaises(Refusal): self.collector.metadata(("alias",), 120.0)
        self.trace.selector.select = lambda _timeout: []
        pumps = []
        self.trace._pump = lambda deadline: pumps.append(deadline)
        self.collector.metadata(PS, 120.0)
        self.assertEqual(pumps, [self.now[0], self.now[0]])
        self.assertEqual(self.meta.calls[-1][0], "metadata")

    def test_actual_metadata_settlement_services_trace_while_original_metadata_is_live(self):
        self.prepare_trace()
        ps = census_bytes([{"pid": 1, "ppid": 0, "uid": 0, "comm": "/sbin/launchd"}])
        buffers = {}
        children = []
        def popen(argv, **kwargs):
            child = Child(900 + len(children))
            child.stdout, child.stderr = Stream(300 + len(children)*2), Stream(301 + len(children)*2)
            buffers[child.stdout.fd] = [ps, b""]
            buffers[child.stderr.fd] = [b""]
            children.append(child)
            return child
        def read(fd, _count): return buffers[fd].pop(0)
        observed_roles = []
        def trace_select(_timeout):
            observed_roles.append(self.collector.meta.metadata_role)
            return []
        self.trace.selector.select = trace_select
        meta = CapturedTransport({"cwd": "/case", "env": {"PATH": "/usr/bin"},
                "kernel_reader": "/pinned/kernel", "metadata_argv": [list(PS)]},
            popen=popen, selector_factory=lambda: Selector(ready=True), clock=lambda: self.now[0],
            reader=read, set_blocking=lambda *_: None, writer=lambda _fd, data: len(data),
            pause=lambda _s: None, journal=lambda _row: None, raw_sink=None,
            original_waiter=lambda _process: 0, now_ns=self.now_ns)
        self.collector = Collector(trace_io=self.trace, metadata_io=meta, observer=self.observer,
                                   clock=lambda: self.now[0], now_ns=self.now_ns,
                                   journal=self.events.append)
        self.assertEqual(self.collector.metadata(PS, 120.0), ps)
        self.assertIn("metadata_1", observed_roles)

    def test_metadata_sink_failure_is_preserved_as_independent_adverse_result(self):
        self.prepare_trace()
        self.meta.metadata = mock.Mock(side_effect=OSError("metadata sink failed"))
        with self.assertRaisesRegex(OSError, "metadata sink"):
            self.collector.metadata(PS, 120.0)
        self.assertFalse(self.collector.metadata_valid)
        self.assertIn("metadata sink failed", self.collector.diagnostics[0])

    def test_metadata_budget_applies_during_binding_and_is_restored_afterward(self):
        self.prepare_trace()
        self.collector.binding_active = True
        self.meta.metadata_serial = 112
        with self.assertRaisesRegex(Refusal, "metadata_cap"):
            self.collector.metadata(PS, 120.0)
        self.assertEqual(self.meta.metadata_serial, 112)
        self.collector.binding_active = False
        self.collector.metadata(PS, 120.0)
        self.assertEqual(self.meta.metadata_serial, 113)

    def test_constructor_requires_two_distinct_captured_transports(self):
        with self.assertRaisesRegex(Refusal, "independent_transports"):
            Collector(trace_io=self.trace, metadata_io=self.trace, observer=self.observer,
                      clock=lambda: self.now[0], now_ns=self.now_ns,
                      journal=lambda _row: None)

    def test_wait_echild_is_sticky_and_never_reaps_original_twice(self):
        self.prepare_trace()
        waiter = mock.Mock(side_effect=ChildProcessError("ECHILD"))
        self.trace.original_waiter = waiter
        first = self.collector.waits()
        second = self.collector.waits()
        self.assertEqual(first["trace"], None)
        self.assertEqual(second["trace"], None)
        waiter.assert_called_once_with(self.trace.registry["trace"]["process"])
        self.assertEqual(set(self.trace.wait_uncertain), {"trace"})
        self.assertEqual(self.trace.loss, "collector_original_wait_unknown")

    def test_branch_refusal_keeps_candidate_evidence(self):
        self.prepare_trace()
        rows = self.bindable_chain()
        rows.insert(2, identity(603, 600, 0, "/usr/bin/sudo"))
        self.observer.censuses = [rows]
        with self.assertRaises(Refusal): self.collector.bind(104.0)
        self.assertTrue(any(r.get("unresolved") for r in self.collector.candidates))
        evidence = json.loads(self.collector.result().evidence_json)
        self.assertTrue(any(r.get("unresolved") for r in evidence["candidates"]))

    def test_collect_requires_two_eofs_but_final_census_uses_outer_deadline(self):
        self.prepare_trace()
        record = self.trace.registry["trace"]
        record["wait"] = 0
        record["eof"]["stdout"] = True
        self.trace.selector.select = lambda _timeout: (self.now.__setitem__(0, 161.0) or [])
        with self.assertRaisesRegex(Refusal, "pipe_window"):
            self.collector.collect(200.0)
        self.assertFalse(record["eof"]["stderr"])

        self.setUp()
        self.prepare_trace()
        record = self.trace.registry["trace"]
        record["wait"] = 0
        record["eof"] = {"stdout": True, "stderr": True}
        record["eof_ns"] = {"stdout": self.now_ns(), "stderr": self.now_ns()}
        record["wait_ns"] = self.now_ns()
        self.assertIsNone(self.collector.collect(200.0))

        self.now[0] = 161.0  # Past ready+60, still before the independent outer deadline.
        self.trace.selector.select = lambda _timeout: []
        self.collector.bound = True
        self.observer.rows = [{"pid": 1, "ppid": 0, "uid": 0}]
        self.assertTrue(self.collector.finalize(200.0))

    def test_binding_requires_rooted_uid_zero_linear_chain_and_converges_leaf(self):
        self.prepare_trace()
        rows = self.bindable_chain()
        self.observer.censuses = [rows, rows]
        self.assertEqual(self.collector.bind(104.0), rows[1:])
        self.assertTrue(self.collector.bound)
        self.assertEqual(self.collector.binding_attempts, 1)

        self.setUp()
        self.prepare_trace()
        initial = [*self.bindable_chain()[:-1], identity(602, 601, 0, "/usr/bin/sudo")]
        final = self.bindable_chain()
        self.observer.censuses = [initial, final, final, final]
        self.assertEqual(self.collector.bind(104.0), final[1:])
        self.assertEqual(self.collector.binding_attempts, 2)

    def test_real_observer_and_kernel_reader_bind_stable_exact_chain_non_adversely(self):
        processes = self.bind_with_real_observer()
        bound = self.collector.bind(104.0)
        self.assertEqual(bound, processes[1:])
        self.assertTrue(self.collector.bound)
        self.assertEqual(self.collector.convergence, [])
        self.assertEqual(self.collector.meta.metadata_serial, 30)
        self.assertEqual(self.collector.config["kernel_reader"], "/pinned/kernel")
        with self.assertRaises(TypeError): self.collector.config["kernel_reader"] = "/other"

    def test_exact_leaf_exec_inside_kernel_ps_kernel_bookend_is_admitted_but_reversal_refused(self):
        init = identity(1, 0, 0, "/sbin/launchd", birth=(101, 2))
        leaf = identity(602, 601, 0, "/usr/bin/sudo", birth=(702, 2))
        observed = identity(602, 601, 0, "/usr/bin/fs_usage", birth=(702, 2))
        self.meta.kernel_records = {1: init, 602: leaf}
        observer = Observer({"target": "/private/case/writer"},
                            exactrecord_reader=pid_trace_kernel.read)
        self.collector = Collector(trace_io=self.trace, metadata_io=self.meta, observer=observer,
                                   clock=lambda: self.now[0], now_ns=self.now_ns,
                                   journal=self.events.append)
        self.collector.start(self.admission())
        initial_rows = census_rows([init, leaf])
        after_rows = census_rows([init, observed])
        self.meta.ps_payloads = [census_bytes(after_rows)]
        result = self.collector._chain_identity(initial_rows[1], initial_rows, 104.0,
                                                allow_growth=False)
        self.assertEqual(result["path"], "/usr/bin/fs_usage")
        self.assertIn("kernel_corroborated_terminal_exec", self.collector.convergence)

        self.setUp()
        leaf_fs = identity(602, 601, 0, "/usr/bin/fs_usage", birth=(702, 2))
        leaf_sudo = identity(602, 601, 0, "/usr/bin/sudo", birth=(702, 2))
        self.meta.kernel_records = {1: init, 602: leaf_fs}
        observer = Observer({"target": "/private/case/writer"},
                            exactrecord_reader=pid_trace_kernel.read)
        self.collector = Collector(trace_io=self.trace, metadata_io=self.meta, observer=observer,
                                   clock=lambda: self.now[0], now_ns=self.now_ns,
                                   journal=self.events.append)
        self.collector.start(self.admission())
        initial_rows = census_rows([init, leaf_fs])
        self.meta.ps_payloads = [census_bytes(census_rows([init, leaf_sudo]))]
        with self.assertRaises(Refusal):
            self.collector._chain_identity(initial_rows[1], initial_rows, 104.0,
                                           allow_growth=False)

    def test_binding_refuses_wrong_root_reused_identity_and_waited_trace(self):
        cases = []
        rooted = self.bindable_chain()
        cases.append([rooted, [identity(77, 1, 503, "/usr/bin/python3.13"),
                               identity(600, 88, 0, "/usr/bin/sudo"), *rooted[2:]]])
        reused = [*rooted]
        reused[-1] = identity(602, 601, 0, "/usr/bin/fs_usage", birth=(20, 1))
        cases.append([rooted, reused])
        for censuses in cases:
            self.setUp(); self.prepare_trace(); self.observer.censuses = censuses
            with self.assertRaises(Refusal): self.collector.bind(104.0)
        self.setUp(); self.prepare_trace(); self.trace.registry["trace"]["wait"] = 0
        with self.assertRaises(Refusal): self.collector.bind(104.0)

    def test_binding_attempt_count_and_metadata_caps_are_bounded(self):
        self.prepare_trace()
        rows = self.bindable_chain()
        self.observer.censuses = [rows[:-1], rows] * 4
        with self.assertRaises(Refusal): self.collector.bind(104.0)
        self.assertEqual(self.collector.binding_attempts, 3)
        self.setUp(); self.prepare_trace(); self.collector.binding_active = True
        self.meta.metadata_serial = 112
        with self.assertRaisesRegex(Refusal, "metadata_cap"):
            self.collector.metadata(PS, 104.0)

    def test_actual_original_wait_and_both_read_zero_eofs_are_recorded(self):
        self.prepare_trace()
        record = self.trace.registry["trace"]
        self.trace._read("trace", "stdout", record["process"].stdout)
        self.trace._read("trace", "stderr", record["process"].stderr)
        record["process"].status = 0
        self.trace.original_waiter = lambda _process: 0
        self.collector.waits()
        self.assertEqual(record["wait"], 0)
        self.assertEqual(record["eof"], {"stdout": True, "stderr": True})
        self.assertEqual(set(record["eof_ns"]), {"stdout", "stderr"})
        self.assertIsInstance(record["wait_ns"], int)
        result = self.collector.result()
        self.assertTrue(result.raw_valid)
        self.assertFalse(result.ready_adverse)
        self.assertEqual(json.loads(result.evidence_json)["diagnostics"], [])

    def test_trace_overflow_stays_adverse_while_metadata_census_settles(self):
        self.prepare_trace()
        record = self.trace.registry["trace"]
        self.trace.reader = lambda _fd, cap: b"x" * cap
        for _ in range(65):
            self.trace._read("trace", "stdout", record["process"].stdout)
        self.assertTrue(self.trace.loss)
        record["wait"] = 0
        record["eof"] = {"stdout": True, "stderr": True}
        self.collector.admission = self.admission()
        self.collector.bound = True
        self.observer.rows = [{"pid": 1, "ppid": 0, "uid": 0}]
        self.assertTrue(self.collector.finalize(150.0))
        result = self.collector.result()
        self.assertFalse(result.raw_valid)
        self.assertTrue(result.custody_settled)
        self.assertEqual(len(self.trace.raw["trace_stdout"]), 262144)

    def test_trace_sink_failure_is_adverse_but_drains_original_pipes_and_wait(self):
        self.prepare_trace()
        record = self.trace.registry["trace"]
        child = record["process"]
        chunks = {child.stdout.fd: [b"first\n", b"second\n", b""],
                  child.stderr.fd: [b""]}
        self.trace.reader = lambda fd, _cap: chunks[fd].pop(0)
        sink_calls = []

        def failing_sink(name, data):
            sink_calls.append((name, bytes(data)))
            raise OSError("injected raw sink failure")

        self.trace._original_raw_sink = failing_sink
        self.trace.raw_sink = self.trace._persist_raw
        self.trace.selector.ready = True
        self.wait_result = 0
        for _ in range(3):
            self.collector._service(self.now[0] + 1)

        self.assertEqual(sink_calls, [("trace_stdout", b"first\n")])
        self.assertEqual(bytes(self.trace.raw["trace_stdout"]), b"first\nsecond\n")
        self.assertEqual(record["eof"], {"stdout": True, "stderr": True})
        self.assertEqual(record["wait"], 0)
        self.assertEqual(len(self.waiter_calls), 1)

        self.collector.bound = True
        self.collector.admission = self.admission()
        self.observer.rows = [{"pid": 1, "ppid": 0, "uid": 0}]
        self.assertTrue(self.collector.finalize(self.now[0] + 1))
        result = self.collector.result()
        self.assertFalse(result.raw_valid)
        self.assertTrue(result.custody_settled)
        evidence = json.loads(result.evidence_json)
        self.assertEqual(evidence["trace_loss"], "raw_sink_failed")
        self.assertEqual(evidence["trace_sink_error"], {
            "type": "OSError", "message": "injected raw sink failure"})

    def test_selector_and_pipe_read_errors_remain_capture_failures(self):
        for source in ("selector", "reader"):
            with self.subTest(source=source):
                self.setUp()
                self.prepare_trace()
                self.trace.selector.ready = True
                if source == "selector":
                    self.trace.selector.select = mock.Mock(
                        side_effect=OSError("injected selector failure"))
                else:
                    self.trace.reader = mock.Mock(
                        side_effect=OSError("injected pipe read failure"))
                self.collector._service(self.now[0] + 1)
                self.assertTrue(self.collector.capture_failed)
                self.assertEqual(self.trace.loss, "collector_capture_failed")
                self.assertIsNone(self.trace.trace_sink_error)
                self.assertEqual(len(self.waiter_calls), 0 if source == "selector" else 1)

    def test_supervisor_identity_change_between_censuses_refuses_binding(self):
        self.prepare_trace()
        initial = self.bindable_chain()
        changed = [identity(77, 1, 503, "/usr/bin/python3.13", birth=(11, 2)),
                   *initial[1:]]
        self.observer.censuses = [initial, changed]
        with self.assertRaisesRegex(Refusal, "supervisor_changed"):
            self.collector.bind(104.0)


if __name__ == "__main__":
    unittest.main()
