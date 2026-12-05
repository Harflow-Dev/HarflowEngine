"""Mock-only tests for the D16 held-writer host connector."""

import os
import unittest
from types import SimpleNamespace
from unittest.mock import patch

from d16_runtime import held_writer_host_connect as module
from d16_runtime.held_writer_checkpoint import Projection
from d16_runtime.held_writer_supervisor import (SpawnResult, Ready, Sample,
    Supervisor, FinalReceipt)
from d16_runtime.held_writer_collector import CapturedTransport, Collector
from d16_runtime.held_writer_native_wait import NativeWait
from d16_runtime.pid_trace_host import Refusal
from d16_runtime.policy import CustodyError
from test_d16_held_writer_committed_collector_capture import CollectorFixture, BOOT


class Clock:
    def __init__(self, value=100): self.value = value
    def __call__(self):
        self.value += 1
        return self.value


class HostConnectTests(unittest.TestCase):
    def make_host(self, **changes):
        clock = changes.pop("now_ns", Clock())
        defaults = dict(base="/scratch/d16", nonce="a" * 32,
            boot="12345678-1234-1234-1234-123456789abc",
            observer_sha256="b" * 64,
            supervisor_identity=dict(pid=80, ppid=1, uid=503,
                start_seconds=10, start_microseconds=2,
                boot="12345678-1234-1234-1234-123456789abc",
                executable="/usr/bin/python3"),
            spawn_factory=lambda binding, retain: SpawnResult("pre_call_refused", None, True),
            keeper_options=dict(waitpid=lambda pid, flags: (pid, 0)),
            ready_directory_fd=9, recorder_directory_fd=10,
            ready_directory=dict(device=1, inode=11),
            recorder_directory=dict(device=1, inode=12), filesystem=SimpleNamespace(),
            sampler_factory=lambda *args: None,
            admission=module.Admission(registry=object(), probe=lambda *args: {}),
            collector_factory=lambda *args: None, now_ns=clock,
            park=lambda seconds: None, recorder=lambda *args: None)
        defaults.update(changes)
        return module.HostConnect(**defaults)

    @staticmethod
    def opened_snapshot(ready_frame=b"ready\n", ready_ns=120):
        from d16_runtime.held_guardian_keeper import Snapshot
        return Snapshot(b"", b"", b"", ready_frame, None, ready_ns,
            ready_ns+1, None, None, None, None, None, False, False, None,
            (), False, True)

    def sampler(self, host, *, sample=None, pinned=None, read_named=None,
                keeper_snapshot=None, recorder=None):
        value = object.__new__(module.Sampler)
        value.now_ns = host.now_ns
        value.read_named = read_named
        value.keeper_snapshot = keeper_snapshot
        value.recorder = host.recorder if recorder is None else recorder
        value.ready_ns, value.ready_frame = 120, b"ready\n"
        value.pinned = pinned or {}
        value.admit = lambda: None
        value.sample = sample or (lambda deadline: (Projection(121, 122, 1, (), b"init"), {}, {}))
        return module.Sampling(value, object())

    def started_bound_pending_collector(self):
        class CountingClock:
            def __init__(self): self.value, self.calls = 100, 0
            def __call__(self):
                self.value += 1
                self.calls += 1
                return self.value

        clock = CountingClock()
        host = self.make_host(now_ns=clock)
        fixture = CollectorFixture()
        fixture.now_ns = host.now_ns
        collector = fixture.collector
        collector.now_ns = host.now_ns
        collector.ns_clock.read = host.now_ns
        collector.trace.now_ns = collector.meta.now_ns = host.now_ns
        collector.trace.ns_clock.read = collector.meta.ns_clock.read = host.now_ns
        collector.original_bindings['guard'] = host.guard
        collector.original_bindings['now_ns'] = host.now_ns
        waits = []

        def pending_wait_factory(child):
            return NativeWait(child, original_type=type(child),
                waitpid=lambda pid, flags: (waits.append((pid, flags)) or (0, 0)),
                now_ns=host.now_ns, park=lambda _seconds: None,
                recorder=lambda *_args: None)

        collector.trace._wait_factory = pending_wait_factory
        collector.original_bindings['trace']['_wait_factory'] = pending_wait_factory
        host.collector_factory = lambda _guard, _now, _retain: collector
        host.token = object()
        writer = dict(pid=42, ppid=30, uid=503, start_seconds=8,
            start_microseconds=3, boot=BOOT, executable='/app/writer', alive=True)
        supervisor = module.HostConnect._row(host.supervisor_identity)
        host.admitted = dict(writer=module.HostConnect._row(writer),
            supervisor=supervisor, case=host.base, boot=host.boot, ready_ns=100,
            checkpoint_ok=True, keeper_open=True,
            permission=dict(case=host.base, boot=host.boot, writer_pid=writer['pid']))
        host.sampling = SimpleNamespace(registry=SimpleNamespace(_io=None))
        host.collector_start(host.token, 10_000)
        return host, fixture, collector, clock, waits

    def test_host_installs_exact_guarded_original_wait_and_pending_witness(self):
        host, fixture, collector, clock, waits = self.started_bound_pending_collector()
        trace = collector.trace
        original, guarded, installed_guard = trace._trace_wait_binding
        self.assertIs(installed_guard, host.guard)
        self.assertIs(trace.original_waiter, guarded)
        self.assertIs(original.__self__, trace)
        self.assertIs(original.__func__, type(trace)._original_wait)
        self.assertTrue(trace._trace_wait_callback_valid(host.guard))

        calls_before_wait = clock.calls
        self.assertEqual(collector.waits(), {'trace': None})
        waiter = trace.retained_waiters['trace']
        child = trace.retained_originals['trace']
        self.assertIs(waiter.original, child)
        self.assertEqual(waiter.raw_result, (0, 0))
        self.assertIsNone(trace._receipts['trace']['raw_wait'])
        self.assertEqual(waits, [(child.pid, os.WNOHANG)])
        self.assertEqual(clock.calls - calls_before_wait, 0,
                         'pending native wait adds no timing sample')

        calls_before_witness = clock.calls
        witness = collector._pending_witness()
        self.assertEqual(witness.pid, child.pid)
        self.assertEqual(witness.raw_wait, (0, 0))
        self.assertEqual(clock.calls, calls_before_witness)
        self.assertEqual(waits, [(child.pid, os.WNOHANG)])
        self.assertEqual(fixture.trace.retained_originals['trace'], child)

        foreign = CollectorFixture()
        replacements = (
            ('naked original', original),
            ('same guard new wrapper', host.guard.wrap(original)),
            ('foreign guard wrapper', module.Interruption().wrap(original)),
            ('foreign transport wrapper', host.guard.wrap(foreign.trace.original_waiter)),
        )
        for label, callback in replacements:
            with self.subTest(callback=label):
                trace.original_waiter = callback
                with self.assertRaisesRegex(Refusal,
                        'collector_pending_original_witness'):
                    collector._pending_witness()
                self.assertEqual(waiter.raw_result, (0, 0))
                self.assertEqual(clock.calls, calls_before_witness)
                self.assertEqual(waits, [(child.pid, os.WNOHANG)])

    def test_legacy_positional_keeper_snapshot_keeps_new_timing_fields_optional(self):
        snapshot = self.opened_snapshot()
        self.assertIsNone(snapshot.stdout_eof_ns)
        self.assertIsNone(snapshot.stderr_eof_ns)
        self.assertIsNone(snapshot.final_received_ns)

    def test_spawn_retains_acquired_original_before_followup_and_is_one_shot(self):
        host = self.make_host()
        original = SimpleNamespace(pid=42)
        seen = []
        def spawn(binding, retain):
            retain(original)
            seen.append(binding)
            return SpawnResult("original", original)
        host.spawn_factory = spawn
        result = host.spawn("binding")
        self.assertIs(result.original, original)
        self.assertIs(host.original, original)
        self.assertEqual(host.retained, [original])
        self.assertEqual(len(seen), 1)
        with self.assertRaises(CustodyError): host.spawn("binding")
        self.assertEqual(len(seen), 1)

    def test_unretained_spawn_and_uncertain_factory_interruption_are_not_retried(self):
        host = self.make_host(spawn_factory=lambda binding, retain:
            SpawnResult("original", SimpleNamespace(pid=43)))
        with self.assertRaises(CustodyError): host.spawn("binding")
        self.assertEqual(len(host.retained), 0)

        raw = SimpleNamespace(pid=44)
        calls = []
        def interrupted(binding, retain):
            retain(raw)
            calls.append("acquired")
            raise KeyboardInterrupt("factory interrupted")
        host = self.make_host(spawn_factory=interrupted)
        with self.assertRaises(KeyboardInterrupt): host.spawn("binding")
        self.assertEqual(host.retained, [raw])
        with self.assertRaises(KeyboardInterrupt): host.guard.call(lambda: calls.append("later"))
        self.assertEqual(calls, ["acquired"])

        host = self.make_host(spawn_factory=lambda binding, retain:
            (retain(SimpleNamespace(pid=1)), SpawnResult("original", SimpleNamespace(pid=2)))[1])
        with self.assertRaises(CustodyError): host.spawn("binding")
        self.assertEqual(len(host.retained_scopes["spawn"]), 1)
        self.assertIsNot(host.retained_scopes["spawn"][0], host.original)

    def test_matching_guardian_wait_is_cached_once_without_secondary_lock(self):
        calls = []
        host = self.make_host(keeper_options={"waitpid": lambda pid, flags:
                (calls.append((pid, flags)) or (pid, 0x2C00))})
        first = host._waitpid(42, 0)
        self.assertEqual(first, (42, 0x2C00))
        self.assertEqual(host.owned_wait_receipt(), first)
        self.assertEqual(host._waitpid(42, 0), first)
        self.assertEqual(calls, [(42, 0)])
        with self.assertRaises(CustodyError): host._waitpid(43, 0)
        self.assertEqual(calls, [(42, 0)])

        replies = iter(((99, 0), (42, 0)))
        host = self.make_host(keeper_options={"waitpid": lambda pid, flags: next(replies)})
        self.assertEqual(host._waitpid(42, 0), (99, 0))
        self.assertIsNone(host.owned_wait_receipt())
        self.assertEqual(host._waitpid(42, 0), (42, 0))
        self.assertEqual(host.owned_wait_receipt(), (42, 0))

    def test_guardian_wait_timing_is_bracketed_only_for_a_terminal_original_row(self):
        replies = iter(((0, 0), (77, 0x2C00)))
        host = self.make_host(keeper_options={"waitpid": lambda pid, flags: next(replies)})
        self.assertEqual(host._waitpid(77, 0), (0, 0))
        pending = host.transport_facts
        self.assertIsNone(pending["wait_before_ns"])
        self.assertIsNone(pending["wait_after_ns"])
        self.assertEqual(host._waitpid(77, 0), (77, 0x2C00))
        facts = host.transport_facts
        self.assertEqual((facts["wait_before_ns"], facts["wait_after_ns"]), (103, 104))
        self.assertEqual(facts["raw_wait"], (77, 0x2C00))
        self.assertEqual(facts["timing_faults"], ())
        facts["wait_before_ns"] = -1
        facts["raw_wait"] = (1, 2)
        self.assertEqual(host.transport_facts["wait_before_ns"], 103)
        self.assertEqual(host.transport_facts["raw_wait"], (77, 0x2C00))

    def test_wait_clock_failures_keep_exact_raw_reap_and_latch_first_interruption(self):
        for phase in ("before", "after"):
            with self.subTest(phase=phase):
                class ClockWithOneFailure:
                    def __init__(self): self.calls = 0
                    def __call__(self):
                        self.calls += 1
                        if (phase == "before" and self.calls == 1) or (phase == "after" and self.calls == 2):
                            raise OSError("timing sample unavailable")
                        return 500 + self.calls
                waits = []
                host = self.make_host(now_ns=ClockWithOneFailure(),
                    keeper_options={"waitpid": lambda pid, flags:
                        (waits.append((pid, flags)) or (pid, 0x2C00))})
                self.assertEqual(host._waitpid(77, 0), (77, 0x2C00))
                facts = host.transport_facts
                self.assertEqual(host.owned_wait_receipt(), (77, 0x2C00))
                self.assertEqual(waits, [(77, 0)])
                self.assertEqual(len(facts["timing_faults"]), 1)
                self.assertIn(phase + "_clock_error", facts["timing_faults"])

        interrupt = KeyboardInterrupt("pre-wait clock interrupted")
        class InterruptOnce:
            def __init__(self): self.calls = 0
            def __call__(self):
                self.calls += 1
                if self.calls == 1: raise interrupt
                return 700 + self.calls
        waits = []
        host = self.make_host(now_ns=InterruptOnce(), keeper_options={
            "waitpid": lambda pid, flags: (waits.append((pid, flags)) or (pid, 0x2C00))})
        self.assertEqual(host._waitpid(77, 0), (77, 0x2C00))
        with self.assertRaises(KeyboardInterrupt) as caught: host.guard.check()
        self.assertIs(caught.exception, interrupt)
        self.assertEqual(host.owned_wait_receipt(), (77, 0x2C00))
        self.assertEqual(waits, [(77, 0)])
        self.assertIn("before_clock_error", host.transport_facts["timing_faults"])

    def test_original_wrong_pid_is_preserved_in_wait_refusal_not_as_owned_reap(self):
        class Pipe:
            def __init__(self, fd): self.fd = fd
            def fileno(self): return self.fd
            def close(self): pass
        class Lock:
            def __enter__(self): return self
            def __exit__(self, *_args): return False
        class Event:
            def is_set(self): return False
            def wait(self, _seconds): pass
            def set(self): pass
        child = SimpleNamespace(pid=77, stdin=Pipe(10), stdout=Pipe(11), stderr=Pipe(12),
                                returncode=None)
        host = self.make_host(keeper_options={"waitpid": lambda pid, flags: (78, 0x2C00)})
        adapter = module.Adapter(child, nonce="a"*32, spawn_start_ns=100,
            spawn_complete_ns=101, now_ns=host.keeper_now_ns, read=lambda fd, size: None,
            set_blocking=lambda fd, enabled: None, waitpid=host._waitpid,
            waitstatus_to_exitcode=lambda status: 0, wnohang=os.WNOHANG,
            thread_factory=lambda **kwargs: self.fail("unexpected thread creation"),
            lock=Lock(), event=Event(), sleep=lambda _seconds: None)
        host.keeper = adapter
        self.assertEqual(adapter._wait_child(child, 0), "invalid_native_wait")
        refusal = adapter.wait_refusal
        self.assertEqual((refusal.category, refusal.pid, refusal.status),
                         ("wrong_pid", 78, 0x2C00))
        self.assertFalse(refusal.matching_reap)
        self.assertIsNone(host.owned_wait_receipt())
        self.assertEqual(host.transport_facts["raw_wait"], None)

    def test_native_and_post_clock_interruptions_preserve_first_original_and_refusal(self):
        class Pipe:
            def __init__(self, fd): self.fd = fd
            def fileno(self): return self.fd
            def close(self): pass
        class Lock:
            def __enter__(self): return self
            def __exit__(self, *_args): return False
        class Event:
            def is_set(self): return False
            def wait(self, _seconds): pass
            def set(self): pass

        native_interrupt = KeyboardInterrupt("native wait interrupted")
        post_clock_interrupt = KeyboardInterrupt("post-wait timing interrupted")
        earlier_interrupt = KeyboardInterrupt("earlier owner interruption")
        for earlier in (None, earlier_interrupt):
            with self.subTest(earlier_latched=earlier is not None):
                class ClockWithPostInterrupt:
                    def __init__(self): self.calls = 0
                    def __call__(self):
                        self.calls += 1
                        if self.calls == 1: return 800
                        if self.calls == 2: raise post_clock_interrupt
                        self.fail("unexpected extra timing sample")
                waits = []
                def native_wait(pid, flags):
                    waits.append((pid, flags))
                    raise native_interrupt
                host = self.make_host(now_ns=ClockWithPostInterrupt(),
                    keeper_options={"waitpid": native_wait})
                if earlier is not None:
                    host.guard.original = earlier
                child = SimpleNamespace(pid=77, stdin=Pipe(20), stdout=Pipe(21),
                    stderr=Pipe(22), returncode=None)
                adapter = module.Adapter(child, nonce="a"*32, spawn_start_ns=100,
                    spawn_complete_ns=101, now_ns=host.keeper_now_ns,
                    read=lambda fd, size: None, set_blocking=lambda fd, enabled: None,
                    waitpid=host._waitpid, waitstatus_to_exitcode=lambda status: 0,
                    wnohang=os.WNOHANG,
                    thread_factory=lambda **kwargs: self.fail("unexpected thread creation"),
                    lock=Lock(), event=Event(), sleep=lambda _seconds: None)
                host.keeper = adapter
                self.assertEqual(adapter._wait_child(child, 0), "invalid_native_wait")
                self.assertEqual(waits, [(77, os.WNOHANG)])
                self.assertEqual(host.transport_facts["timing_faults"],
                                 ("after_clock_error",))
                self.assertIsNone(host.owned_wait_receipt())
                self.assertIsNone(host.transport_facts["raw_wait"])
                refusal = adapter.wait_refusal
                self.assertEqual(refusal.category, "native_error")
                self.assertEqual(refusal.error_type, "KeyboardInterrupt")
                with self.assertRaises(KeyboardInterrupt) as caught: host.guard.check()
                self.assertIs(caught.exception,
                              earlier if earlier is not None else native_interrupt)
                self.assertIs(host.guard.original,
                              earlier if earlier is not None else native_interrupt)

    def test_ready_and_fresh_admission_attempts_are_consumed_on_refusal(self):
        host = self.make_host()
        host.keeper = SimpleNamespace(snapshot=self.opened_snapshot())
        attempts = []
        host.sampler_factory = lambda *args: (attempts.append("sampler") or
            (_ for _ in ()).throw(ValueError("fake sampler refusal")))
        class Reader:
            def __init__(self, *args, **kwargs): pass
            def __call__(self, *args): return {"data": b"ready"}
        with patch.object(module, "CaseReader", Reader):
            for _ in range(2):
                with self.assertRaises((ValueError, CustodyError)):
                    host.ready(host.keeper.snapshot, 500)
        self.assertEqual(attempts, ["sampler"])
        self.assertTrue(host.ready_attempted)

        host = self.make_host()
        host.keeper = SimpleNamespace(snapshot=self.opened_snapshot())
        host.token = object()
        host.first = Projection(121, 122, 1, (), b"")
        writer = dict(pid=2, ppid=1, uid=503, start_seconds=3,
            start_microseconds=1, boot=host.boot, executable="/app/writer")
        host.sampling = self.sampler(host, pinned={"roles": {"writer": writer}})
        probes = []
        host.admission = module.Admission(object(), lambda *args:
            (probes.append("probe") or {"writer": {}, "supervisor": {}}))
        for _ in range(2):
            with self.assertRaises(CustodyError):
                host.fresh_gate(host.keeper.snapshot, Ready(120, host.token), 900)
        self.assertEqual(probes, ["probe"])
        self.assertTrue(host.fresh_attempted)

    def test_no_creation_is_settled_only_for_exact_empty_collector_and_scope(self):
        host = self.make_host()
        host.selector_used = True
        empty = object.__new__(Collector)
        empty.creation_attempted = False
        empty.trace = SimpleNamespace(registry={})
        empty.meta = SimpleNamespace(registry={})
        host.collector = empty
        self.assertTrue(host.collector_finalize(1000))

        host.collector = SimpleNamespace(creation_attempted=False,
            trace=SimpleNamespace(registry={}), meta=SimpleNamespace(registry={}))
        with self.assertRaises(CustodyError): host.collector_finalize(1000)

        host.collector = empty
        host.retained_scopes["collector"].append(object())
        empty.finalize = lambda deadline: True
        self.assertFalse(host.collector_finalize(1000))

    def test_ready_uses_exact_case_reader_and_binds_sampler_registry_and_opaque_token(self):
        def factory(read, snapshot, guard, now, deadline, retain):
            read("held-ready.json", 16384)
            return self.sampler(host, pinned={}, read_named=read,
                keeper_snapshot=snapshot, recorder=host.recorder)
        host = self.make_host(sampler_factory=factory)
        host.keeper = SimpleNamespace(snapshot=self.opened_snapshot())
        captured = []
        class Reader:
            def __init__(self, fd, **kwargs):
                captured.append((fd, kwargs["expected_directory"], kwargs["deadline_ns"]))
            def __call__(self, name, cap):
                self_name_cap.append((name, cap))
                return {"data": b'{"schema":"ready"}'}
        self_name_cap = []
        with patch.object(module, "CaseReader", Reader):
            ready = host.ready(host.keeper.snapshot, 500)
        self.assertIsInstance(ready, Ready)
        self.assertEqual(captured, [(9, host.ready_directory, 500)])
        self.assertEqual(self_name_cap, [("held-ready.json", 16384)])
        self.assertEqual(host.ready_bytes, b'{"schema":"ready"}')
        self.assertIsNotNone(ready.admission)
        self.assertIsNot(ready.admission, host.admission.registry)
        with self.assertRaises(CustodyError): host.sample(Ready(ready.ready_ns, object()), 600)

    def test_sample_requires_exact_opaque_token_and_three_part_capture(self):
        host = self.make_host()
        evidence = Projection(121, 125, 1, (), b"init")
        calls = []
        sampling = self.sampler(host, sample=lambda deadline: (calls.append(deadline) or (evidence, {"raw": b"x"}, {"receipt": 1})))
        host.sampling, host.token = sampling, object()
        host.first = None
        with self.assertRaises(CustodyError): host.sample(Ready(120, "copied token"), 600)
        self.assertEqual(calls, [])
        sample = host.sample(Ready(120, host.token), 600)
        self.assertIsInstance(sample, Sample)
        self.assertIs(sample.evidence, evidence)
        self.assertIs(host.first, evidence)
        self.assertEqual(host.samples, [(evidence, {"raw": b"x"}, {"receipt": 1})])
        self.assertEqual(calls, [600])

        host.token = object()
        host.sampling = self.sampler(host, sample=lambda deadline: (evidence, {}))
        with self.assertRaises(CustodyError): host.sample(Ready(120, host.token), 600)

    def test_fresh_gate_requires_distinct_supervisor_and_exact_live_rows(self):
        boot = "12345678-1234-1234-1234-123456789abc"
        writer = dict(pid=40, ppid=30, uid=503, start_seconds=8, start_microseconds=3,
                      boot=boot, executable="/app/writer")
        fake = dict(pid=41, ppid=30, uid=503, start_seconds=8, start_microseconds=4,
                    boot=boot, executable="/app/fake")
        owner = dict(pid=30, ppid=1, uid=503, start_seconds=7, start_microseconds=1,
                     boot=boot, executable="/app/owner")
        outer = dict(pid=80, ppid=1, uid=503, start_seconds=9, start_microseconds=1,
                     boot=boot, executable="/usr/bin/python3")
        host = self.make_host(supervisor_identity=owner)
        host.keeper = SimpleNamespace(snapshot=self.opened_snapshot())
        host.token = object()
        host.first = Projection(121, 122, 1, (), b"")
        host.sampling = self.sampler(host, pinned={"roles": {"writer": writer, "fake": fake}})
        rows = {"writer": host._row(writer), "supervisor": host._row(owner)}
        host.admission = module.Admission(object(), lambda *args: rows)
        result = host.fresh_gate(host.keeper.snapshot, Ready(120, host.token), 900)
        self.assertTrue(result)
        self.assertTrue(host.admitted["checkpoint_ok"])
        self.assertEqual(host.admitted["writer"], rows["writer"])
        host.admitted = None
        host.admission = module.Admission(object(), lambda *args: {**rows, "fake": rows["writer"]})
        with self.assertRaises(CustodyError):
            host.fresh_gate(host.keeper.snapshot, Ready(120, host.token), 900)

    def test_collector_requires_real_collector_type_shared_clock_and_empty_registries(self):
        host = self.make_host()
        host.token, host.admitted = object(), {"checkpoint_ok": True}
        trace = SimpleNamespace(now_ns=host.now_ns, registry={}, selector=SimpleNamespace(),
            popen=None, clock=None, reader=None, set_blocking=None, writer=None, pause=None,
            sink=None, raw_sink=None, _original_raw_sink=None, original_waiter=None)
        meta = SimpleNamespace(now_ns=host.now_ns, registry={}, selector=SimpleNamespace(),
            popen=None, clock=None, reader=None, set_blocking=None, writer=None, pause=None,
            sink=None, raw_sink=None, _original_raw_sink=None, original_waiter=None)
        observer = SimpleNamespace(reader=None, inventory_reader=None)
        collector = object.__new__(module.Collector)
        collector.trace, collector.meta, collector.observer = trace, meta, observer
        collector.clock = lambda: 101
        collector.journal = lambda *args: None
        calls = []
        collector.start = lambda admission: calls.append(admission)
        host.collector_factory = lambda guard, now, retain: collector
        host.collector_start(host.token, 900)
        self.assertIs(host.collector, collector)
        self.assertEqual(calls, [{"checkpoint_ok": True}])
        self.assertTrue(host.selector_used)
        with self.assertRaises(CustodyError): host.collector_start(host.token, 900)

    def test_interrupted_collector_callback_latches_and_prevents_later_effects(self):
        host = self.make_host()
        failure = KeyboardInterrupt("collector selector interrupted")
        effects = []
        host.token, host.admitted = object(), {"checkpoint_ok": True}
        trace = SimpleNamespace(now_ns=host.now_ns, registry={}, selector=SimpleNamespace(),
            popen=None, clock=None, reader=None, set_blocking=None, writer=None, pause=None,
            sink=None, raw_sink=None, _original_raw_sink=None, original_waiter=None)
        meta = SimpleNamespace(now_ns=host.now_ns, registry={}, selector=SimpleNamespace(),
            popen=None, clock=None, reader=None, set_blocking=None, writer=None, pause=None,
            sink=None, raw_sink=None, _original_raw_sink=None, original_waiter=None)
        collector = object.__new__(module.Collector)
        collector.trace, collector.meta = trace, meta
        collector.observer = SimpleNamespace(reader=None, inventory_reader=None)
        collector.clock = lambda: 101
        collector.journal = lambda *args: effects.append("journal")
        def interrupted(_admission):
            effects.append("start")
            raise failure
        collector.start = interrupted
        host.collector_factory = lambda guard, now, retain: collector
        with self.assertRaises(KeyboardInterrupt) as caught:
            host.collector_start(host.token, 900)
        self.assertIs(caught.exception, failure)
        self.assertEqual(effects, ["start"])
        with self.assertRaises(KeyboardInterrupt) as later:
            host.guard.call(lambda: effects.append("later effect"))
        self.assertIs(later.exception, failure)
        self.assertEqual(effects, ["start"])

    def test_final_decoder_receives_same_captured_ready_bytes_and_only_fixed_files(self):
        host = self.make_host()
        snapshot = self.opened_snapshot()
        snapshot = snapshot.__class__(b"", b"", b"", snapshot.ready_frame,
            b"final-frame", snapshot.ready_ns, snapshot.ready_received_ns,
            None, None, None, None, None, True, True, 0, (), True, True)
        host.keeper = SimpleNamespace(snapshot=snapshot)
        host.original = SimpleNamespace(pid=55)
        host.raw_wait = (55, 0)
        host.ready_bytes = b'captured-ready-bytes'
        reads = []
        class Reader:
            def __init__(self, fd, **kwargs):
                reads.append(("init", fd, kwargs["expected_directory"], kwargs["deadline_ns"]))
            def __call__(self, name, cap):
                reads.append((name, cap))
                return {"data": name.encode("ascii")}
        decoded = []
        expected = object()
        def decode(**kwargs):
            decoded.append(kwargs)
            return expected
        with patch.object(module, "FinalReader", Reader), \
             patch.object(module, "decode_final_evidence", decode):
            result = host.final_receipt(snapshot, 1000)
        self.assertIs(result, expected)
        self.assertEqual([item for item in reads if item[0] != "init"],
                         [("held-final.json", 16384), ("held-retained.json", 33554432)])
        self.assertEqual(reads[0][1], 10)
        self.assertEqual(decoded[0]["ready_bytes"], b'captured-ready-bytes')
        self.assertIs(decoded[0]["final_frame"], snapshot.final_frame)

        host.raw_wait = (56, 0)
        with patch.object(module, "FinalReader", Reader), \
             patch.object(module, "decode_final_evidence", decode):
            with self.assertRaises(CustodyError): host.final_receipt(snapshot, 1000)

    def test_actual_collector_swallows_selector_interrupt_but_host_reraises_original(self):
        host = self.make_host()
        host.token = object()
        boot = "12345678-1234-1234-1234-123456789abc"
        host.admitted = {"writer": dict(pid=42, ppid=30, uid=503, birth=[8, 3],
                boot=boot, path="/app/writer", alive=True),
            "supervisor": dict(pid=30, ppid=1, uid=503, birth=[7, 1],
                boot=boot, path="/app/owner", alive=True),
            "case": "/scratch/d16", "boot": boot,
            "ready_ns": 101, "checkpoint_ok": True, "keeper_open": True,
            "permission": {"case": "/scratch/d16", "boot": "12345678-1234-1234-1234-123456789abc", "writer_pid": 42}}
        failure = KeyboardInterrupt("fake selector interrupted")
        class Selector:
            def __init__(self): self.calls = 0
            def select(self, _timeout):
                self.calls += 1
                raise failure
        selector = Selector()
        shared = host.now_ns
        def make_transport():
            return CapturedTransport({"cwd": "/scratch", "env": {}},
                popen=lambda *args, **kwargs: self.fail("unexpected process launch"),
                selector_factory=lambda: selector, clock=lambda: 200,
                reader=lambda fd, count: b"", set_blocking=lambda *args: None,
                writer=lambda *args: 0, pause=lambda _delay: None,
                journal=lambda row: None, raw_sink=lambda *args: None,
                original_waiter=lambda process: None, now_ns=shared)
        collector = Collector(trace_io=make_transport(), metadata_io=make_transport(),
            observer=SimpleNamespace(reader=None, inventory_reader=None), clock=lambda: 200, now_ns=shared,
            journal=lambda row: None)
        def acquire(role, argv):
            collector.trace.registry[role] = dict(process=SimpleNamespace(pid=99), pid=99,
                argv=tuple(argv), wait=None, eof={"stdout": False, "stderr": False},
                eof_delivered={"stdout": False, "stderr": False}, registered={"stdout", "stderr"})
            collector.trace.raw[role+"_stdout"] = bytearray()
            collector.trace.raw[role+"_stderr"] = bytearray()
            return {"pid": 99}
        collector.trace._start = acquire
        host.collector_factory = lambda guard, now, retain: collector
        host.collector_start(host.token, 1000)
        self.assertTrue(collector.creation_attempted)
        self.assertIn("trace", collector.trace.registry)
        with self.assertRaises(KeyboardInterrupt) as caught:
            host.guard.call(collector._service, 300)
        self.assertIs(caught.exception, failure)
        self.assertTrue(collector.capture_failed)
        self.assertEqual(selector.calls, 1)
        with self.assertRaises(KeyboardInterrupt) as later:
            host.guard.call(collector.result)
        self.assertIs(later.exception, failure)
        self.assertEqual(selector.calls, 1)

    def started_actual_collector(self, *, clock, original_waiter, raw_sink):
        host = self.make_host(now_ns=clock)
        boot = host.boot
        writer = dict(pid=42, ppid=30, uid=503, start_seconds=8,
            start_microseconds=3, boot=boot, executable="/app/writer")
        supervisor = host.supervisor_identity
        host.token = object()
        host.admitted = {"writer": module.HostConnect._row(writer),
            "supervisor": module.HostConnect._row(supervisor),
            "case": host.base, "boot": boot, "ready_ns": 100,
            "checkpoint_ok": True, "keeper_open": True,
            "permission": dict(case=host.base, boot=boot, writer_pid=writer["pid"])}
        selector = SimpleNamespace(select=lambda _timeout: ())
        def collector_factory(guard, now, retain):
            def transport():
                return CapturedTransport({"cwd": "/scratch", "env": {}},
                    popen=lambda *args, **kwargs: self.fail("unexpected process launch"),
                    selector_factory=lambda: selector, clock=lambda: 200,
                    reader=lambda fd, count: b"", set_blocking=lambda *args: None,
                    writer=lambda *args: 0, pause=lambda _delay: None,
                    journal=lambda row: None, raw_sink=raw_sink,
                    original_waiter=original_waiter, now_ns=now)
            return Collector(trace_io=transport(), metadata_io=transport(),
                observer=SimpleNamespace(reader=None, inventory_reader=None),
                clock=lambda: 200, now_ns=now, journal=lambda row: None)
        host.collector_factory = collector_factory
        base_factory = host.collector_factory
        def factory(guard, now, retain):
            def acquire(role, argv):
                process = SimpleNamespace(pid=99)
                value.trace.registry[role] = dict(process=process, pid=99,
                    argv=tuple(argv), wait=None, eof={"stdout": False, "stderr": False},
                    eof_delivered={"stdout": False, "stderr": False}, registered={"stdout", "stderr"})
                value.trace.raw[role+"_stdout"] = bytearray()
                value.trace.raw[role+"_stderr"] = bytearray()
                return {"pid": 99}
            value = base_factory(guard, now, retain)
            value.trace._start = acquire
            return value
        host.collector_factory = factory
        host.collector_start(host.token, 1000)
        return host, host.collector, selector

    def test_actual_clock_waiter_and_raw_sink_interrupts_survive_collector_conversion(self):
        class InterruptibleClock(Clock):
            def __init__(self): super().__init__(100); self.failure = None
            def __call__(self):
                if self.failure is not None: raise self.failure
                return super().__call__()

        # _NsClock converts the wrapped host clock interruption into Refusal;
        # HostConnect must surface the exact original KeyboardInterrupt afterward.
        clock_failure = KeyboardInterrupt("fake shared clock interrupted")
        clock = InterruptibleClock()
        host, collector, _selector = self.started_actual_collector(
            clock=clock, original_waiter=lambda child: None, raw_sink=lambda *args: None)
        clock.failure = clock_failure
        with self.assertRaises(KeyboardInterrupt) as caught:
            host.guard.call(collector.ns_clock.stamp)
        self.assertIs(caught.exception, clock_failure)
        with self.assertRaises(KeyboardInterrupt) as later:
            host.guard.call(collector.result)
        self.assertIs(later.exception, clock_failure)

        wait_failure = KeyboardInterrupt("fake original waiter interrupted")
        waiter_calls = []
        host, collector, _selector = self.started_actual_collector(
            clock=Clock(100),
            original_waiter=lambda child: (waiter_calls.append(child) or (_ for _ in ()).throw(wait_failure)),
            raw_sink=lambda *args: None)
        with self.assertRaises(KeyboardInterrupt) as caught:
            host.guard.call(collector.trace.waits)
        self.assertIs(caught.exception, wait_failure)
        self.assertEqual(waiter_calls, [collector.trace.registry["trace"]["process"]])
        self.assertEqual(set(collector.trace.wait_uncertain), {"trace"})
        with self.assertRaises(KeyboardInterrupt) as later:
            host.guard.call(collector.trace.waits)
        self.assertIs(later.exception, wait_failure)
        self.assertEqual(len(waiter_calls), 1)

        sink_failure = KeyboardInterrupt("fake raw recorder interrupted")
        sink_calls = []
        host, collector, _selector = self.started_actual_collector(
            clock=Clock(100), original_waiter=lambda child: None,
            raw_sink=lambda *args: (sink_calls.append(args) or (_ for _ in ()).throw(sink_failure)))
        with self.assertRaises(KeyboardInterrupt) as caught:
            collector.trace.raw_sink("trace_stdout", b"raw bytes")
        self.assertIs(caught.exception, sink_failure)
        self.assertEqual(len(sink_calls), 1)
        self.assertEqual(collector.trace.trace_sink_error["type"], "KeyboardInterrupt")
        with self.assertRaises(KeyboardInterrupt) as later:
            host.guard.call(collector.trace.waits)
        self.assertIs(later.exception, sink_failure)

    def test_supervisor_host_fake_confirms_and_adversely_settles_same_originals(self):
        for status, qualified, expected in ((0, True, "confirmed"),
                                             (76 << 8, False, "adverse_settled")):
            with self.subTest(status=status):
                self._run_supervisor_host_scenario(status, qualified, expected)

    def _run_supervisor_host_scenario(self, raw_status, qualification, expected_kind):
        boot = "12345678-1234-1234-1234-123456789abc"
        tick = Clock(1000)
        owner = dict(pid=30, ppid=1, uid=503, start_seconds=7, start_microseconds=1,
                     boot=boot, executable="/app/owner")
        outer = dict(pid=80, ppid=1, uid=503, start_seconds=9, start_microseconds=1,
                     boot=boot, executable="/usr/bin/python3")
        writer = dict(pid=40, ppid=30, uid=503, start_seconds=8, start_microseconds=3,
                      boot=boot, executable="/app/writer")
        fake = dict(pid=41, ppid=30, uid=503, start_seconds=8, start_microseconds=4,
                    boot=boot, executable="/app/fake")
        admission_rows = {"writer": module.HostConnect._row(writer),
                          "supervisor": module.HostConnect._row(outer)}
        sampler_registry = SimpleNamespace(custody_settled=lambda: True)
        admission_registry = SimpleNamespace(custody_settled=lambda: True)
        original = SimpleNamespace(pid=77, stdin=object(), stdout=object(), stderr=object())
        supervisor_holder = []

        class FakeKeeper:
            def __init__(self, child, *, nonce, now_ns, waitpid, **kwargs):
                self.child, self.waitpid = child, waitpid
                self.snapshot = HostConnectTests.opened_snapshot(
                    b"D16-HELD-READY " + nonce.encode() + b" 1001 " + b"c"*64 + b"\n", 1001)
            def start(self): pass
            def request_stop(self):
                status = self.waitpid(self.child.pid, 0)[1]
                close_start, close_end = tick(), tick()
                self.snapshot = self.snapshot.__class__(b"", b"", b"",
                    self.snapshot.ready_frame, final_frame, self.snapshot.ready_ns,
                    self.snapshot.ready_received_ns, "requested", close_start, close_end,
                    None, None, True, True, os.waitstatus_to_exitcode(status),
                    (), True, True)
            @property
            def setup_error(self): return None

        final_raw = b"mock guardian final"
        final_frame = (b"D16-HELD-FINAL " + b"a"*32 + b" "
                       + __import__("hashlib").sha256(final_raw).hexdigest().encode() + b"\n")
        host = self.make_host(now_ns=tick, supervisor_identity=outer,
            spawn_factory=lambda binding, retain: (retain(original), SpawnResult("original", original))[1],
            keeper_options={"waitpid": lambda pid, flags: (pid, raw_status)},
            admission=module.Admission(admission_registry, lambda *args: admission_rows))
        sample_number = [0]
        def sampler_factory(read, snapshot, guard, now, deadline, retain):
            ready_data = b'{"schema":"d16-held-ready-v1"}'
            read("held-ready.json", 16384)
            sampler = object.__new__(module.Sampler)
            sampler.now_ns, sampler.ready_ns = now, 1001
            sampler.read_named, sampler.keeper_snapshot = read, snapshot
            sampler.recorder = host.recorder
            sampler.ready_frame = snapshot().ready_frame
            sampler.pinned = {"roles": {"writer": writer, "owner": owner, "fake": fake}}
            sampler.admit = lambda: None
            def sample(limit):
                sample_number[0] += 1
                start, end = host.now_ns(), host.now_ns()
                evidence = Projection(start, end, sample_number[0], (), b"init")
                return evidence, {"capture": b"x"}, {"receipt": True}
            sampler.sample = sample
            return module.Sampling(sampler, sampler_registry)
        host.sampler_factory = sampler_factory

        def collector_factory(guard, now, retain):
            def transport():
                return CapturedTransport({"cwd": "/scratch", "env": {}},
                    popen=lambda *args, **kwargs: self.fail("unexpected process launch"),
                    selector_factory=lambda: SimpleNamespace(select=lambda timeout: ()),
                    clock=lambda: now()/module.NS, reader=lambda fd, count: b"",
                    set_blocking=lambda *args: None, writer=lambda *args: 0,
                    pause=lambda delay: None, journal=lambda row: None,
                    raw_sink=lambda *args: None, original_waiter=lambda child: None,
                    now_ns=now)
            collector = Collector(trace_io=transport(), metadata_io=transport(),
                observer=SimpleNamespace(reader=None, inventory_reader=None), clock=lambda: now()/module.NS,
                now_ns=now, journal=lambda row: None)
            def acquire(role, argv):
                collector.trace.registry[role] = dict(process=SimpleNamespace(pid=88), pid=88,
                    argv=tuple(argv), wait=None, wait_ns=None,
                    eof={"stdout": False, "stderr": False},
                    eof_ns={}, eof_delivered={"stdout": False, "stderr": False},
                    registered={"stdout", "stderr"})
                collector.trace.raw[role+"_stdout"] = bytearray()
                collector.trace.raw[role+"_stderr"] = bytearray()
                return {"pid": 88}
            collector.trace._start = acquire
            collector.bind_limit = None
            def bind(deadline):
                self.assertEqual(deadline, (1001 + 60*module.NS)/module.NS)
                collector.bind_limit = min(deadline, collector.start_ns/module.NS + 2.5)
                collector.bound = True
            def collect(deadline):
                self.assertGreater(deadline, host.keeper_now_ns()/module.NS)
                record = collector.trace.registry["trace"]
                record["wait"] = 0
                record["wait_ns"] = collector.start_ns + 1
                record["eof"] = {"stdout": True, "stderr": True}
                record["eof_ns"] = {"stdout": collector.start_ns+2,
                                    "stderr": collector.start_ns+3}
            collector.bind = bind
            collector.collect = collect
            collector.result = lambda: SimpleNamespace(bound=True, raw_valid=True, metadata_valid=True)
            def finalize(deadline):
                self.assertEqual(deadline, supervisor_holder[0].deadline/module.NS)
                return True
            collector.finalize = finalize
            return collector
        host.collector_factory = collector_factory

        class CaseReader:
            def __init__(self, fd, **kwargs): pass
            def __call__(self, name, cap): return {"data": b"captured-ready"}
        class FinalReader:
            def __init__(self, fd, **kwargs): pass
            def __call__(self, name, cap): return {"data": name.encode()}
        decoded = FinalReceipt(final_raw, "a"*32, boot, True, qualification, True)
        with patch.object(module, "Adapter", FakeKeeper), \
             patch.object(module, "CaseReader", CaseReader), \
             patch.object(module, "FinalReader", FinalReader), \
             patch.object(module, "decode_final_evidence", lambda **kwargs: decoded):
            supervisor = Supervisor(host.ports(), spec_path="/scratch/spec",
                expected_parent={"pid": 1}, expected_boot=boot,
                expected_groups={"gid": 503, "egid": 503, "supplementary": ()}, nonce="a"*32)
            supervisor_holder.append(supervisor)
            outcome = supervisor.run()
        self.assertEqual(outcome.kind, expected_kind, outcome.reasons)
        self.assertIs(outcome.original, original)
        self.assertIs(host.keeper.child, original)
        self.assertEqual(host.retained, [original])
        self.assertEqual(host.owned_wait_receipt(), (77, raw_status))
        self.assertTrue(supervisor.attempted, outcome.reasons)
        self.assertTrue(host.collector.bound, outcome.reasons)
        self.assertEqual(host.collector.bind_limit,
                         host.collector.start_ns/module.NS + 2.5)
        self.assertEqual(len(host.samples), 2, outcome.reasons)
        self.assertEqual(host.samples[0][0].start_ns, host.samples[0][0].end_ns - 1)
        self.assertEqual(host.collector.trace.registry["trace"]["pid"], 88)
