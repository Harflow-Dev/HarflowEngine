"""Fake-port tests for foreground authentication custody and classification."""

import unittest

from d16_runtime.held_writer_native_wait import NativeWait
import d16_runtime.held_writer_owner_auth as owner_auth
from d16_runtime.held_writer_owner_auth import ForegroundAuth, Ports, WorkerStarted
from d16_runtime.held_writer_owner_handoff import (
    AuthResult, Classification, Context, GateResult,
)
from d16_runtime.policy import CustodyError


class Original:
    pid = 503
    returncode = None
    stdin = stdout = stderr = None


class FakeAuth:
    def __init__(self, *, raw_status=0, popen_error=None, start_error=None,
                 native_error=None, native_recorder_error=None,
                 auth_receipt_error=None, start_receipt_mode="valid",
                 run_worker_while_starting=False, run_worker_during_retain=False,
                 passive_error=None):
        self.events = []
        self.original = Original()
        self.raw_status = raw_status
        self.popen_error = popen_error
        self.start_error = start_error
        self.native_error = native_error
        self.native_recorder_error = native_recorder_error
        self.auth_receipt_error = auth_receipt_error
        self.start_receipt_mode = start_receipt_mode
        self.run_worker_while_starting = run_worker_while_starting
        self.run_worker_during_retain = run_worker_during_retain
        self.passive_error = passive_error
        self.passive_calls = 0
        self.passive_override = None
        self.in_start_worker = False
        self.waiter_override = None
        self.waiter_calls = []
        self.worker = None
        self.worker_calls = 0
        self.wait_calls = []
        self.native_receipts = []
        self.clock_calls = 0
        self.context = Context(object())
        self.auth = ForegroundAuth(Ports(
            start_worker=self.start_worker, popen=self.popen, retain=self.retain,
            native_wait=self.native_wait, park=self.park,
            passive_park=self.passive_park, now_ns=self.now_ns,
            receipt=self.auth_receipt,
        ))

    def start_worker(self, worker, *, daemon):
        self.events.append(("start_worker", daemon))
        if self.start_error is not None:
            raise self.start_error
        self.worker = worker
        if self.run_worker_while_starting:
            self.in_start_worker = True
            try:
                worker()
            finally:
                self.in_start_worker = False
        if self.start_receipt_mode == "none":
            return None
        if self.start_receipt_mode == "wrong-callback":
            return WorkerStarted(object(), object())
        if self.start_receipt_mode == "missing-original":
            return WorkerStarted(worker, None)
        if self.start_receipt_mode == "wrong-type":
            return object()
        return WorkerStarted(worker, object())

    def popen(self, argv, **kwargs):
        self.events.append(("popen", argv, kwargs))
        if self.popen_error is not None:
            raise self.popen_error
        return self.original

    def retain(self, original):
        self.events.append(("retain", original))
        if self.run_worker_during_retain:
            self.in_start_worker = True
            try:
                self.worker()
            finally:
                self.in_start_worker = False
        return ("retained", original)

    def waitpid(self, pid, flags):
        self.wait_calls.append((pid, flags))
        if self.native_error is not None:
            raise self.native_error
        return (pid, self.raw_status)

    def native_recorder(self, kind, receipt):
        self.native_receipts.append((kind, receipt))
        self.events.append(("native_record", kind, receipt))
        if kind == "native-wait" and self.native_recorder_error is not None:
            raise self.native_recorder_error

    def native_wait(self, original):
        self.events.append(("native_wait", original))
        self.waiter_calls.append(original)
        if self.waiter_override is not None:
            return self.waiter_override
        return NativeWait(original, original_type=Original, waitpid=self.waitpid,
            now_ns=self.now_ns, park=lambda _: self.events.append(("native_park",)),
            recorder=self.native_recorder)

    def now_ns(self):
        self.clock_calls += 1
        self.events.append(("now_ns", self.clock_calls))
        return self.clock_calls

    def park(self, seconds):
        self.events.append(("park", seconds))
        if self.in_start_worker:
            raise RuntimeError("worker failed while prepared")
        if self.worker is not None and self.worker_calls == 0:
            self.worker_calls += 1
            self.worker()

    def passive_park(self, seconds):
        self.passive_calls += 1
        self.events.append(("passive_park", seconds))
        if self.passive_override is not None:
            return self.passive_override(seconds)
        if self.passive_error is not None:
            raise self.passive_error
        self.park(seconds)

    def auth_receipt(self, kind, value):
        self.events.append(("auth_receipt", kind, value))
        if kind == "auth-original-wait" and self.auth_receipt_error is not None:
            raise self.auth_receipt_error

    def run(self, gate=None):
        gate = gate or GateResult(self.context, Classification.ACCEPTED, object())
        return self.auth.authenticate(self.context, gate)


class ForegroundAuthTests(unittest.TestCase):
    def test_gate_precedes_worker_and_exact_inherited_popen_contract(self):
        run = FakeAuth()
        result = run.run()
        names = [e[0] for e in run.events]
        self.assertEqual(names[0], "start_worker")
        self.assertEqual(run.events[0], ("start_worker", False))
        self.assertIs(type(run.auth.record.worker), WorkerStarted)
        self.assertIs(run.auth.record.worker.callback, run.worker)
        self.assertIsNotNone(run.auth.record.worker.original)
        self.assertLess(names.index("start_worker"), names.index("popen"))
        popen = next(e for e in run.events if e[0] == "popen")
        self.assertEqual(popen[1], ("/usr/bin/sudo", "-v"))
        self.assertEqual(popen[2], {"stdin": None, "stdout": None, "stderr": None,
                                    "close_fds": True, "pass_fds": ()})
        self.assertIs(type(result), AuthResult)
        self.assertIs(result.status.original, run.original)
        self.assertIs(result.status.context, run.context)
        self.assertIs(result.status.receipt, run.auth.record.completion)
        self.assertEqual(result.classification, Classification.ACCEPTED)
        self.assertEqual(run.wait_calls, [(run.original.pid, 1)])
        self.assertEqual(names.count("native_wait"), 1)
        self.assertEqual(names.count("popen"), 1)
        self.assertIs(run.auth.record.retained[1], run.original)

    def test_gate_failure_never_starts_worker_or_spawns(self):
        for gate in (GateResult(Context(object()), Classification.ACCEPTED, object()),
                     GateResult(None, Classification.ACCEPTED, object()),
                     GateResult(None, Classification.REFUSED, object()),
                     GateResult(None, Classification.ACCEPTED, None)):
            with self.subTest(gate=gate):
                run = FakeAuth()
                with self.assertRaises(CustodyError):
                    run.run(gate)
                self.assertEqual(run.events, [])
                with self.assertRaises(CustodyError):
                    run.run()
                self.assertEqual(run.events, [])

    def test_worker_start_failure_precedes_popen_and_consumes_attempt(self):
        failure = RuntimeError("worker startup failed")
        run = FakeAuth(start_error=failure)
        with self.assertRaisesRegex(RuntimeError, "worker startup failed") as raised:
            run.run()
        self.assertIs(raised.exception, failure)
        self.assertEqual([e[0] for e in run.events], ["start_worker"])
        self.assertIs(run.auth.record.slot, owner_auth._CLOSED)
        self.assertIs(run.auth.record.slot, owner_auth._CLOSED)
        self.assertIs(run.auth.record.errors[0][0], failure)
        self.assertIsNotNone(run.auth.record.errors[0][1])
        with self.assertRaises(CustodyError):
            run.run()
        self.assertEqual(len(run.events), 1)

    def test_malformed_worker_start_receipts_close_slot_without_popen(self):
        for mode in ("none", "wrong-callback", "missing-original", "wrong-type"):
            with self.subTest(mode=mode):
                run = FakeAuth(start_receipt_mode=mode)
                with self.assertRaises(CustodyError):
                    run.run()
                self.assertIs(run.auth.record.slot, owner_auth._CLOSED)
                self.assertEqual([e[0] for e in run.events], ["start_worker"])
                self.assertEqual(run.wait_calls, [])
                with self.assertRaises(CustodyError):
                    run.run()
                self.assertEqual([e[0] for e in run.events], ["start_worker"])

    def test_prepared_worker_failure_is_detected_before_popen(self):
        run = FakeAuth(run_worker_while_starting=True)
        with self.assertRaises(CustodyError):
            run.run()
        self.assertIsNotNone(run.auth.record.completion)
        self.assertIsNotNone(run.auth.record.completion.error)
        self.assertIs(run.auth.record.slot, owner_auth._CLOSED)
        self.assertEqual([e[0] for e in run.events].count("start_worker"), 1)
        self.assertEqual([e[0] for e in run.events].count("popen"), 0)
        self.assertEqual(run.wait_calls, [])

    def test_prepared_worker_failure_during_retain_prevents_publication(self):
        run = FakeAuth(run_worker_during_retain=True)
        with self.assertRaises(CustodyError):
            run.run()
        self.assertEqual([e[0] for e in run.events].count("popen"), 1)
        self.assertEqual([e[0] for e in run.events].count("native_wait"), 0)
        self.assertIs(run.auth.record.slot, owner_auth._CLOSED)
        self.assertIsNone(run.auth.record.ack)
        self.assertIsNotNone(run.auth.record.completion)
        self.assertIsNone(run.auth.record.completion.original)
        self.assertEqual(run.wait_calls, [])

    def test_uncertain_popen_closes_prepared_worker_without_retry_and_retains_error(self):
        failure = RuntimeError("popen outcome uncertain")
        run = FakeAuth(popen_error=failure)
        with self.assertRaisesRegex(RuntimeError, "popen outcome uncertain") as raised:
            run.run()
        self.assertIs(raised.exception, failure)
        self.assertIs(run.auth.record.errors[0][0], failure)
        self.assertIsNotNone(run.auth.record.errors[0][1])
        self.assertIs(run.auth.record.slot, run.auth.record.ack)
        self.assertIsNotNone(run.auth.record.completion)
        self.assertIsNone(run.auth.record.completion.original)
        self.assertEqual([e[1] for e in run.events if e[0] == "auth_receipt"],
                         ["auth-idle-abandoned"])
        self.assertEqual([e[0] for e in run.events].count("popen"), 1)
        self.assertEqual(run.wait_calls, [])

    def test_interruption_before_original_transfer_closes_exact_idle_sentinel(self):
        interruption = KeyboardInterrupt("Popen interrupted before transfer")
        run = FakeAuth(popen_error=interruption)
        with self.assertRaises(KeyboardInterrupt) as raised:
            run.run()
        self.assertIs(raised.exception, interruption)
        self.assertIs(run.auth.record.first_interruption, interruption)
        self.assertIs(run.auth.record.slot, owner_auth._CLOSED)
        self.assertIs(run.auth.record.ack, owner_auth._CLOSED)
        self.assertIsNone(run.auth.record.completion.original)
        self.assertEqual([e[1] for e in run.events if e[0] == "auth_receipt"],
                         ["auth-idle-abandoned"])
        self.assertEqual(run.wait_calls, [])

    def test_publication_ack_wait_receipt_and_single_native_wait(self):
        run = FakeAuth()
        result = run.run()
        events = run.events
        native_wait = next(i for i, e in enumerate(events) if e[0] == "native_wait")
        receipt = next(i for i, e in enumerate(events)
                       if e[0] == "auth_receipt" and e[1] == "auth-original-wait")
        self.assertLess(next(i for i, e in enumerate(events) if e[0] == "popen"), native_wait)
        self.assertLess(native_wait, receipt)
        self.assertIs(run.auth.record.ack.original, run.original)
        self.assertIs(run.auth.record.completion.original, run.original)
        self.assertEqual(run.wait_calls, [(run.original.pid, 1)])
        self.assertEqual(run.worker_calls, 1)
        self.assertEqual(result.status.raw_status, 0)

    def test_first_interruption_after_publication_waits_for_receipt_then_rethrows(self):
        run = FakeAuth()
        first = KeyboardInterrupt("first foreground interruption")
        original_park = run.park

        def interrupt_on_first_park(seconds):
            if run.worker_calls == 0:
                original_park(seconds)
                raise first
            original_park(seconds)

        run.auth.ports = Ports(run.auth.ports.start_worker, run.auth.ports.popen,
            run.auth.ports.retain, run.auth.ports.native_wait, interrupt_on_first_park,
            run.auth.ports.passive_park,
            run.auth.ports.now_ns, run.auth.ports.receipt)
        with self.assertRaises(KeyboardInterrupt) as raised:
            run.run()
        self.assertIs(raised.exception, first)
        self.assertIs(run.auth.record.first_interruption, first)
        self.assertIsNotNone(run.auth.record.completion)
        self.assertEqual(run.wait_calls, [(run.original.pid, 1)])
        self.assertTrue(any(e[:2] == ("auth_receipt", "auth-original-wait")
                            for e in run.events))

    def test_initial_finish_interruption_passively_settles_before_rethrow(self):
        run = FakeAuth()
        first = KeyboardInterrupt("initial finish interruption")
        original_finish = run.auth._finish
        invoked = False

        def interrupted_finish(context, transfer):
            nonlocal invoked
            if not invoked:
                invoked = True
                self.assertIsNone(run.auth.record.ack)
                raise first
            return original_finish(context, transfer)

        run.auth._finish = interrupted_finish
        with self.assertRaises(KeyboardInterrupt) as raised:
            run.run()
        self.assertIs(raised.exception, first)
        self.assertIs(run.auth.record.first_interruption, first)
        self.assertIsNotNone(run.auth.record.completion)
        self.assertIs(run.auth.record.ack.original, run.original)
        self.assertEqual(run.wait_calls, [(run.original.pid, 1)])
        self.assertEqual([e[0] for e in run.events].count("popen"), 1)
        self.assertEqual(run.waiter_calls, [run.original])
        self.assertTrue(any(e[:2] == ("auth_receipt", "auth-original-wait")
                            for e in run.events))

    def test_initial_guarded_finish_dispatch_interruption_settles_same_worker(self):
        run = FakeAuth()
        first = KeyboardInterrupt("guarded dispatch interruption")
        original_guarded = run.auth._guarded_finish
        invoked = False

        def interrupted_guarded(context, transfer):
            nonlocal invoked
            if not invoked:
                invoked = True
                self.assertIsNone(run.auth.record.ack)
                raise first
            return original_guarded(context, transfer)

        run.auth._guarded_finish = interrupted_guarded
        with self.assertRaises(KeyboardInterrupt) as raised:
            run.run()
        self.assertIs(raised.exception, first)
        self.assertIs(run.auth.record.first_interruption, first)
        self.assertIsNotNone(run.auth.record.completion)
        self.assertIs(run.auth.record.ack.original, run.original)
        self.assertEqual(run.wait_calls, [(run.original.pid, 1)])
        self.assertEqual([e[0] for e in run.events].count("popen"), 1)
        self.assertEqual(run.waiter_calls, [run.original])
        self.assertTrue(any(e[:2] == ("auth_receipt", "auth-original-wait")
                            for e in run.events))

    def test_interruption_before_transfer_closes_idle_worker_without_auth_result(self):
        first = KeyboardInterrupt("before transfer")
        run = FakeAuth(popen_error=first)
        with self.assertRaises(KeyboardInterrupt) as raised:
            run.run()
        self.assertIs(raised.exception, first)
        self.assertIs(run.auth.record.first_interruption, first)
        self.assertIs(run.auth.record.slot, owner_auth._CLOSED)
        self.assertIs(run.auth.record.ack, owner_auth._CLOSED)
        self.assertIsNotNone(run.auth.record.completion)
        self.assertIsNone(run.auth.record.completion.original)
        self.assertEqual(run.wait_calls, [])
        self.assertEqual([e[1] for e in run.events if e[0] == "auth_receipt"],
                         ["auth-idle-abandoned"])

    def test_worker_refusal_followed_by_foreground_interruption_preserves_both(self):
        first = KeyboardInterrupt("after worker refusal")
        run = FakeAuth(native_error=OSError("native wait refused"))
        original_park = run.park

        def worker_then_interrupt(seconds):
            original_park(seconds)
            if run.worker_calls:
                raise first

        run.auth.ports = Ports(run.auth.ports.start_worker, run.auth.ports.popen,
            run.auth.ports.retain, run.auth.ports.native_wait, worker_then_interrupt,
            run.auth.ports.passive_park, run.auth.ports.now_ns,
            run.auth.ports.receipt)
        with self.assertRaises(KeyboardInterrupt) as raised:
            run.run()
        self.assertIs(raised.exception, first)
        self.assertIs(run.auth.record.first_interruption, first)
        self.assertIsInstance(run.auth.record.completion.error, CustodyError)
        self.assertIs(run.auth.record.completion.original, run.original)
        self.assertEqual(run.wait_calls, [(run.original.pid, 1)])

    def test_passive_observer_interruptions_settle_or_block_with_original_retained(self):
        first = KeyboardInterrupt("primary park interruption")
        second = SystemExit("passive park interruption")
        run = FakeAuth()
        def settle_then_interrupt(seconds):
            run.park(seconds)
            raise second

        run.auth.ports = Ports(run.auth.ports.start_worker, run.auth.ports.popen,
            run.auth.ports.retain, run.auth.ports.native_wait,
            lambda _seconds: (_ for _ in ()).throw(first),
            settle_then_interrupt, run.auth.ports.now_ns,
            run.auth.ports.receipt)
        with self.assertRaises(KeyboardInterrupt) as raised:
            run.run()
        self.assertIs(raised.exception, first)
        self.assertIsNotNone(run.auth.record.completion)
        self.assertEqual(run.wait_calls, [(run.original.pid, 1)])

        run = FakeAuth()
        primary = KeyboardInterrupt("primary observer interrupted")
        repeated = KeyboardInterrupt("passive observer repeatedly interrupted")
        run.auth.ports = Ports(run.auth.ports.start_worker, run.auth.ports.popen,
            run.auth.ports.retain, run.auth.ports.native_wait,
            lambda _seconds: (_ for _ in ()).throw(primary),
            lambda _seconds: (_ for _ in ()).throw(repeated),
            run.auth.ports.now_ns, run.auth.ports.receipt)
        with self.assertRaises(KeyboardInterrupt) as raised:
            run.run()
        self.assertIs(raised.exception, primary)
        self.assertTrue(run.auth.record.observation_blocked)
        self.assertIsInstance(run.auth.record.slot, owner_auth.Published)
        self.assertIs(run.auth.record.slot.original, run.original)
        self.assertIsNone(run.auth.record.completion)
        self.assertEqual(run.wait_calls, [])

        run = FakeAuth(passive_error=RuntimeError("passive park refused"))
        primary = KeyboardInterrupt("primary park interrupted")
        run.auth.ports = Ports(run.auth.ports.start_worker, run.auth.ports.popen,
            run.auth.ports.retain, run.auth.ports.native_wait,
            lambda _seconds: (_ for _ in ()).throw(primary),
            run.auth.ports.passive_park, run.auth.ports.now_ns,
            run.auth.ports.receipt)
        with self.assertRaises(KeyboardInterrupt) as raised:
            run.run()
        self.assertIs(raised.exception, primary)
        self.assertTrue(run.auth.record.observation_blocked)
        self.assertIsInstance(run.auth.record.slot, owner_auth.Published)
        self.assertIs(run.auth.record.slot.original, run.original)
        self.assertIsNone(run.auth.record.completion)
        self.assertEqual(run.wait_calls, [])

    def test_observation_clock_is_disabled_after_first_invalid_receipt(self):
        run = FakeAuth()
        calls = 0

        def invalid_once_then_fail():
            nonlocal calls
            calls += 1
            if calls == 1:
                return True
            raise AssertionError("clock called after its invalid receipt")

        transfer = owner_auth.Published(run.original)
        run.auth.record.slot = transfer
        run.worker = run.auth._worker
        run.auth.ports = Ports(run.auth.ports.start_worker, run.auth.ports.popen,
            run.auth.ports.retain, run.auth.ports.native_wait, run.auth.ports.park,
            run.auth.ports.passive_park, invalid_once_then_fail,
            run.auth.ports.receipt)
        completion = run.auth._observe(transfer)
        self.assertEqual(calls, 1)
        self.assertIsNotNone(completion)
        self.assertEqual(completion.raw, (run.original.pid, 0))
        self.assertEqual(run.wait_calls, [(run.original.pid, 1)])

    def test_second_interruption_does_not_replace_first(self):
        run = FakeAuth()
        first, second = KeyboardInterrupt("first"), SystemExit("second")
        passive_calls = 0

        def interrupted_primary_park(_seconds):
            raise first

        def interrupted_then_settle(seconds):
            nonlocal passive_calls
            passive_calls += 1
            if passive_calls == 1:
                raise second
            run.park(seconds)

        run.auth.ports = Ports(run.auth.ports.start_worker, run.auth.ports.popen,
            run.auth.ports.retain, run.auth.ports.native_wait,
            interrupted_primary_park, interrupted_then_settle,
            run.auth.ports.now_ns, run.auth.ports.receipt)
        with self.assertRaises(KeyboardInterrupt) as raised:
            run.run()
        self.assertIs(raised.exception, first)
        self.assertIs(run.auth.record.first_interruption, first)
        self.assertEqual([record[0] for record in run.auth.record.errors], [first, second])
        self.assertEqual(run.wait_calls, [(run.original.pid, 1)])
        self.assertEqual(passive_calls, 2)
        self.assertIsNotNone(run.auth.record.completion)

    def test_native_wait_recorder_failure_keeps_original_raw_wait(self):
        failure = RuntimeError("native recorder failed")
        run = FakeAuth(native_recorder_error=failure)
        with self.assertRaises(CustodyError):
            run.run()
        completion = run.auth.record.completion
        self.assertIs(completion.original, run.original)
        self.assertEqual(completion.raw, (run.original.pid, 0))
        self.assertEqual(completion.status, 0)
        self.assertEqual(run.wait_calls, [(run.original.pid, 1)])
        self.assertIsNotNone(completion.error)

    def test_prepolled_or_stale_native_wait_is_rejected_without_second_wait(self):
        run = FakeAuth()
        stale = NativeWait(run.original, original_type=Original,
            waitpid=lambda pid, flags: (0, 0), now_ns=run.now_ns,
            park=lambda _: None, recorder=lambda *_: None)
        self.assertIsNone(stale.poll())
        self.assertEqual(stale.raw_result, (0, 0))
        run.waiter_override = stale
        with self.assertRaises(CustodyError):
            run.run()
        self.assertIs(run.auth.record.completion.original, run.original)
        self.assertIsInstance(run.auth.record.completion.error, CustodyError)
        self.assertEqual(run.wait_calls, [])
        self.assertEqual(run.waiter_calls, [run.original])
        self.assertIsNone(run.auth.record.first_interruption)

    def test_bad_or_retrograde_observation_clock_preserves_completed_original(self):
        for values in ((20, True), (20, 19)):
            with self.subTest(values=values):
                run = FakeAuth()
                observed = iter(values)
                clock = lambda: next(observed)
                run.auth.ports = Ports(run.auth.ports.start_worker, run.auth.ports.popen,
                    run.auth.ports.retain, run.auth.ports.native_wait, run.auth.ports.park,
                    run.auth.ports.passive_park,
                    clock, run.auth.ports.receipt)
                with self.assertRaises(CustodyError):
                    run.run()
                self.assertIsNotNone(run.auth.record.completion)
                self.assertIs(run.auth.record.completion.original, run.original)
                self.assertEqual(run.auth.record.completion.raw, (run.original.pid, 0))
                self.assertEqual(run.wait_calls, [(run.original.pid, 1)])
                self.assertIsNone(run.auth.record.first_interruption)
                self.assertIsNone(run.auth.record.completion.error)

    def test_auth_receipt_failure_preserves_raw_wait_and_does_not_reap_again(self):
        failure = RuntimeError("auth receipt failed")
        run = FakeAuth(auth_receipt_error=failure)
        with self.assertRaisesRegex(RuntimeError, "auth receipt failed"):
            run.run()
        completion = run.auth.record.completion
        self.assertIs(completion.original, run.original)
        self.assertEqual(completion.raw, (run.original.pid, 0))
        self.assertEqual(completion.status, 0)
        self.assertEqual(run.wait_calls, [(run.original.pid, 1)])

    def test_exit_classification_and_signal_or_native_error_refusal(self):
        run = FakeAuth(raw_status=7 << 8)
        result = run.run()
        self.assertEqual(result.classification, Classification.REFUSED)
        self.assertEqual(result.status.raw_status, 7 << 8)

        run = FakeAuth(raw_status=9)
        with self.assertRaises(CustodyError):
            run.run()
        self.assertIsNone(run.auth.record.first_interruption)
        self.assertEqual(run.auth.record.completion.raw, (run.original.pid, 9))

        run = FakeAuth(native_error=OSError("wait unavailable"))
        with self.assertRaises(CustodyError):
            run.run()
        self.assertIs(run.auth.record.completion.original, run.original)
        self.assertEqual(run.wait_calls, [(run.original.pid, 1)])


if __name__ == "__main__":
    unittest.main()
