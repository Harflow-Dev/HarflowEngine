"""Composed fake-only checks for guardian-native custody and publication."""

import os
import unittest
from collections import deque
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

from d16_runtime import held_guardian_host as host_module
from d16_runtime import held_guardian_host_io as host_io
from d16_runtime import held_guardian_native_wait as native
from d16_runtime import held_guardian_system as system
from d16_runtime import held_guardian_system_core as guardian_core
from d16_runtime import pid_trace_kernel
from d16_runtime.held_guardian_receipts import Result
from d16_runtime.held_guardian_system_receipts import encode
from d16_runtime.held_observer import HeldObserver
from d16_runtime.held_writer_final_evidence import decode_final_evidence
from d16_runtime.policy import CustodyError
from d16_runtime.held_writer_host_connect import Interruption
from test_d16_held_guardian_native_wait import OSApi, Original, PopenFactory
from test_d16_held_writer_final_evidence import BASE, Fixture


class Recorder:
    def __init__(self):
        self.paths = {"case": Path("/case"), "recorder": Path("/recorder")}
        self.pins = {"case": (1, 10, 503, 0o40700), "recorder": (1, 20, 503, 0o40700)}
        self.events = []
        self.complete = True

    def admit(self): pass
    def check(self, _name): pass
    def record(self, event, payload, deadline): self.events.append((event, payload, deadline))


def bound_spec(base="/case"):
    return dict(base=Path(base), repo=Path(base) / "repo", observer=Path("/observer"),
        fake=Path("/fake"), ctl=Path("/ctl"), kernel_reader=Path("/kernel"),
        fake_interpreter=Path("/python"), fake_interpreter_sha256="f" * 64,
        kernel_reader_sha256="k" * 64, nonce="a" * 32)


def effects_for(spec, recorder, child, waits, *, clock_ns_values=(10, 11), write=None):
    os_api = OSApi()
    os_api.child = child
    if write is not None:
        os_api.write = write
    popen = PopenFactory(child)
    wait_calls = []
    def waitpid(pid, flags):
        wait_calls.append((pid, flags))
        return waits.popleft()
    clock_values = iter(clock_ns_values)
    guard = Interruption()
    fx = system.SystemEffects(spec, recorder, os_api=os_api, popen=popen,
        clock=lambda: 1.0, clock_ns=lambda: next(clock_values), pause=lambda _seconds: None,
        native_wait=dict(original_type=Original, waitpid=waitpid, now_ns=lambda: 100,
                         park=lambda _seconds: None, interruption=guard))
    fx.pin = lambda *_args: None
    return fx, os_api, popen, wait_calls


def add_raw_roster(fixture):
    rows = []
    for item in fixture.retained["originals"]:
        status = 256 if item["argv"][:1] == ["/usr/sbin/lsof"] else 0
        row = dict(original=item["original"], pid=item["pid"],
            raw_result=[item["pid"], status], returncode=1 if status else 0,
            refused=False, reason=None, refusal_recorder_error=None, recorder_error=None,
            events={"native-wait": dict(pid=item["pid"], raw=[item["pid"], status],
                                        returncode=1 if status else 0)})
        item["native_wait"] = dict(row, raw_result=list(row["raw_result"]),
            events={key: dict(value, raw=list(value["raw"]))
                    for key, value in row["events"].items()})
        rows.append(row)
    fixture.retained["raw_guardian_roster"] = rows
    fixture.refresh()


class RunBoundCompositionTests(unittest.TestCase):
    def invoke_bound(self, children, registered):
        spec = bound_spec()
        recorder = Recorder()
        effects, _os, _popen, _waits = effects_for(spec, recorder, Original(700), deque())
        effects.children = list(children)
        host = SimpleNamespace(spec=spec, registry=SimpleNamespace(
            originals=[SimpleNamespace(child=child) for child in registered],
            expect_native_wait=True), retained_evidence=lambda: {})
        guardian = SimpleNamespace(birth=10.0, run=lambda: Result((), (), True, True, False))
        published, sentinel = [], RuntimeError("preserve hold reached")
        class Hold:
            def wait(self): raise sentinel
        hold = Hold()
        loaded = {key: value for key, value in spec.items()
                  if key not in {"fake_interpreter", "fake_interpreter_sha256",
                                 "kernel_reader", "kernel_reader_sha256"}}
        with mock.patch.object(guardian_core, "preflight"), \
             mock.patch.object(guardian_core, "publish", side_effect=lambda _host, result, _deadline:
                 published.append(result) or False), self.assertRaisesRegex(RuntimeError, "preserve hold"):
            system.run_bound("case", expected_parent={}, expected_boot="boot", prespawn_ns=10_000_000_000,
                expected_groups=(), effects=effects, load_spec=lambda _path: {
                    **loaded},
                host_factory=lambda *_args: host, guardian_factory=lambda *_args: guardian,
                hold_factory=lambda: hold)
        return published[0], hold, effects

    def test_unmatched_and_duplicate_system_effect_children_preserve_and_hold(self):
        original, extra = object(), object()
        for children, registered in (([original, extra], [original]),
                                     ([original, original], [original, extra])):
            with self.subTest(child_count=len(children), registered_count=len(registered)):
                result, hold, effects = self.invoke_bound(children, registered)
                self.assertIn("unregistered_original", result.reasons)
                self.assertFalse(result.return_allowed)
                self.assertTrue(result.retain_required)
                self.assertIsNotNone(hold)
                self.assertEqual(len(effects.children), len(children))


class HostSettlementCompositionTests(unittest.TestCase):
    @staticmethod
    def observer_argv(spec):
        return [str(spec["observer"]), "--exact", "d16_observer_server", "--ignored",
                "--nocapture", "--test-threads=1"]

    def make_host(self, child, waits):
        spec = bound_spec("/private/case")
        recorder = Recorder()
        fx, os_api, popen, wait_calls = effects_for(spec, recorder, child, deque(waits))
        host = host_module.Host(spec, fx)
        argv = self.observer_argv(spec)
        owned = host.registry.acquire(argv, {"PATH": "/usr/bin:/bin", "RUST_TEST_NOCAPTURE": "1"},
                                      20.0, kind="observer")
        return host, owned, fx, os_api, popen, wait_calls

    def test_settle_owned_joins_observer_original_when_held_observer_was_never_created(self):
        child = Original(731, stdout=(b"captured\n", b""), stderr=(b"",))
        host, owned, _fx, _os, _popen, waits = self.make_host(child, ((731, 0),))
        self.assertIsNone(host.observer)
        result = host.settle_owned(20.0)
        self.assertTrue(result.complete)
        self.assertTrue(owned.complete)
        self.assertEqual(owned.wait_result, 0)
        self.assertEqual(waits, [(731, os.WNOHANG)])
        self.assertEqual(child.wait_calls, 0)
        retained = host.retained_evidence()
        self.assertEqual(retained["raw_guardian_roster"][0]["raw_result"], (731, 0))

    def test_held_observer_close_uses_guarded_original_stdin_close_and_native_wait(self):
        child = Original(732, stdout=(b"",), stderr=(b"",))
        host, owned, fx, _os, _popen, waits = self.make_host(child, ((0, 0), (732, 0)))
        host.phase_deadline = 20.0
        proxy = host_io.ObserverChild(child, fx.clock, lambda: host.phase_deadline, owned=owned)
        observer = HeldObserver(proxy, read=host._read, write=host._write, clock=fx.clock,
            pause=host._pause, spawned_at=0.0, deadline=20.0,
            close_stdin=lambda: native.close_stdin(owned))
        observer._stage = 6  # Isolate original close/drain/wait from request protocol tests.
        host.observer = observer
        result = host.settle_owned(20.0)
        self.assertTrue(result.complete)
        self.assertEqual(observer.wait_result, 0)
        self.assertTrue(observer.stdin_closed and observer.stdout_eof and observer.stderr_eof)
        self.assertEqual(child.stdin.close_calls, 1)
        self.assertEqual(waits, [(732, os.WNOHANG), (732, os.WNOHANG)])
        self.assertEqual(child.wait_calls, 0)

    def test_incomplete_kernel_input_is_not_closed_or_waited_and_run_bound_holds(self):
        spec = bound_spec()
        recorder = Recorder()
        child = Original(733)
        write_calls = []
        def short_write(_fd, data):
            write_calls.append(bytes(data))
            return len(data) - 1
        fx, os_api, popen, wait_calls = effects_for(spec, recorder, child, deque(()), write=short_write)
        captured = {}
        def host_factory(loaded_spec, effects, *_args):
            host = host_module.Host(loaded_spec, effects)
            host.registry.candidates.add(child.pid)
            try:
                host.registry.acquire(pid_trace_kernel.argv(str(spec["kernel_reader"])),
                    host_io.ENV, 20.0,
                    input_data=f"{child.pid}\n".encode())
            except CustodyError:
                pass
            captured["host"] = host
            return host
        class Hold:
            def __init__(self): self.calls = 0
            def wait(self):
                self.calls += 1
                if self.calls == 1: raise KeyboardInterrupt
                raise RuntimeError("preserve hold reached")
        hold = Hold()
        loaded = {key: value for key, value in spec.items()
                  if key not in {"fake_interpreter", "fake_interpreter_sha256",
                                 "kernel_reader", "kernel_reader_sha256"}}
        def guardian_factory(host, _clock):
            def run():
                captured["settlement"] = host.settle_owned(20.0)
                return Result((), ("owned input unresolved",), False, False, True)
            return SimpleNamespace(birth=10.0, run=run)
        with mock.patch.object(guardian_core, "preflight"), mock.patch.object(guardian_core, "publish", return_value=False), \
             self.assertRaisesRegex(RuntimeError, "preserve hold"):
            system.run_bound("case", expected_parent={}, expected_boot="boot", prespawn_ns=10_000_000_000,
                expected_groups=(), effects=fx, load_spec=lambda _path: {
                    **loaded}, host_factory=host_factory,
                guardian_factory=guardian_factory, hold_factory=lambda: hold)
        owned = captured["host"].registry.originals[0]
        self.assertTrue(owned.input_unresolved)
        self.assertFalse(captured["settlement"].complete)
        self.assertEqual(write_calls, [f"{child.pid}\n".encode()])
        self.assertEqual(child.stdin.close_calls, 0)
        self.assertEqual(wait_calls, [])
        self.assertEqual(os_api.read_calls, [])
        self.assertEqual(hold.calls, 2)
        self.assertEqual(len(popen.calls), 1)

    def test_active_registry_policy_downgrade_refuses_before_any_native_wait(self):
        child = Original(734)
        host, owned, _fx, _os, _popen, waits = self.make_host(child, ((734, 0),))
        owned.registry.expect_native_wait = False
        with self.assertRaisesRegex(CustodyError, "native wait policy changed"):
            owned.step()
        self.assertEqual(waits, [])
        self.assertEqual(child.wait_calls, 0)
        self.assertEqual(child.stdout.close_calls + child.stderr.close_calls, 0)


class ReceiptCompositionTests(unittest.TestCase):
    @staticmethod
    def thaw(value):
        if hasattr(value, "items"):
            return {key: ReceiptCompositionTests.thaw(item) for key, item in value.items()}
        if isinstance(value, (tuple, list)):
            return [ReceiptCompositionTests.thaw(item) for item in value]
        return value

    def test_real_retained_lsof_exit_256_round_trips_and_unknown_raw_pair_refuses(self):
        spec = bound_spec(BASE)
        recorder = Recorder()
        child = Original(703, stdout=(b"",), stderr=(b"",))
        clock_ns = iter((56, 58))
        fx, _os, _popen, waits = effects_for(spec, recorder, child, deque(((703, 256),)),
                                              clock_ns_values=clock_ns)
        host = host_module.Host(spec, fx)
        owned = host.registry.acquire(["/usr/sbin/lsof", "-t", "+D", BASE + "/state"],
                                      host_io.ENV, 20.0)
        settlement = host.settle_owned(20.0)
        self.assertTrue(settlement.complete)
        self.assertEqual(owned.wait_result, 1)
        self.assertEqual(waits, [(703, os.WNOHANG)])
        generated = self.thaw(host.retained_evidence())
        item, raw_row = generated["originals"][0], generated["raw_guardian_roster"][0]
        self.assertEqual(item["wait_result"], 1)
        self.assertEqual(item["native_wait"]["raw_result"], [703, 256])
        self.assertNotIn("native_wait", generated["observer"] or {})
        real_receipt_bytes = encode(host.retained_evidence())
        self.assertIs(type(real_receipt_bytes), bytes)

        fixture = Fixture()
        add_raw_roster(fixture)
        self.assertNotIn("native_wait", fixture.retained["observer"])
        fixture.retained["originals"][3] = item
        fixture.retained["raw_guardian_roster"][3] = raw_row
        fixture.refresh()
        receipt = decode_final_evidence(**fixture.args(), require_raw_guardian_roster=True)
        self.assertTrue(receipt.guardian_return_allowed)
        self.assertTrue(receipt.disposition_complete)

        fixture.retained["raw_guardian_roster"][3].update(
            raw_result=None, returncode=None, refused=True, reason="native wait pending", events={})
        fixture.refresh()
        with self.assertRaises(CustodyError):
            decode_final_evidence(**fixture.args(), require_raw_guardian_roster=True)


if __name__ == "__main__":
    unittest.main()
