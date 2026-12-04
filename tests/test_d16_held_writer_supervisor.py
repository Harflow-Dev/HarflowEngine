"""Mock-only tests for held-writer outer supervision."""

import hashlib
import unittest
from types import SimpleNamespace

from d16_runtime.held_writer_checkpoint import PairEvidence, Projection, pair
from d16_runtime.held_writer_supervisor import (
    CollectorEvidence, FinalReceipt, Ports, Ready, Sample, SpawnResult,
    Supervisor,
)
from d16_runtime.policy import CustodyError


NS = 1_000_000_000
BOOT = "12345678-1234-4234-8234-123456789abc"
NONCE = "0123456789abcdef0123456789abcdef"


class Clock:
    def __init__(self, value=100 * NS):
        self.value = value

    def __call__(self):
        return self.value


class FakeKeeper:
    def __init__(self, ready_ns, *, status=0, setup_error=None, stderr=b"",
                 pending=b"", faults=(), close_reason="requested",
                 close_started=None, close_completed=None, calls=None,
                 stop_error=None):
        self.setup_error = setup_error
        self.starts = 0
        self.stop_calls = 0
        self.calls = calls
        self.stop_error = stop_error
        self.snapshot = SimpleNamespace(
            ready_frame=b"ready", done=True, clean_ready=True, ready_ns=ready_ns,
            ready_received_ns=ready_ns,
            stdout_eof=True, stderr_eof=True, wait_status=status, stderr=stderr,
            pending=pending, faults=faults, close_reason=close_reason,
            close_started_ns=ready_ns + 8, close_completed_ns=ready_ns + 9,
            close_error=None, final_frame=None)

    def start(self): self.starts += 1
    def request_stop(self):
        self.stop_calls += 1
        if self.calls is not None: self.calls.append("stop")
        if self.stop_error is not None:
            raise self.stop_error


class SupervisorTests(unittest.TestCase):
    def make_run(self, *, spawn=None, ready_delay=False, status=0,
                 setup_error=None, stderr=b"", pending=b"", faults=(),
                 close_reason="requested", sample_bad=False,
                 collector_bad=False, collector_finish_error=False,
                 collector_finalize=True, sampler_settled=True,
                 journal_error=False, final_receipt="DEFAULT", pair_refuses=False,
                 expire_at_collector_finish=False, boundary_timing=False,
                 bad_digest=False, invalid_clock_at_collector_finish=False,
                 exact_collector_boundary=False, future_collector_timestamps=False,
                 future_sample_timestamps=False, pipes=None, sample_before_invocation=False,
                 collector_wait_after_sample=False, expire_at_fresh_gate=False,
                 interrupt_at=None, final_interrupt_at=None, stop_error=None):
        clock = Clock()
        original = SimpleNamespace(**(pipes or {
            "stdin": object(), "stdout": object(), "stderr": object()}))
        events, calls, keeper_refs, bindings, ready_deadlines = [], [], [], [], []
        collector_start_times, collector_return_times, collector_receipts = [], [], []
        ready_ns = clock.value
        keeper = FakeKeeper(ready_ns, status=status, setup_error=setup_error,
                            stderr=stderr, pending=pending, faults=faults,
                            close_reason=close_reason, calls=calls,
                            stop_error=stop_error)
        if boundary_timing:
            keeper.snapshot.close_started_ns = ready_ns + 61 * NS
            keeper.snapshot.close_completed_ns = ready_ns + 70 * NS
        receipt_raw = b"closed guardian receipt"
        receipt = (FinalReceipt(receipt_raw, NONCE, BOOT, True, status == 0, True)
                   if final_receipt == "DEFAULT" else final_receipt)
        keeper.snapshot.final_frame = (
            b"D16-HELD-FINAL " + NONCE.encode() + b" "
            + hashlib.sha256(receipt.raw if type(receipt) is FinalReceipt else b"absent")
                .hexdigest().encode() + b"\n")
        if bad_digest:
            keeper.snapshot.final_frame = keeper.snapshot.final_frame.replace(b"D16-", b"X16-")
        pre_start, pre_end = ((ready_ns + 28 * NS, ready_ns + 29 * NS) if boundary_timing
                              else (ready_ns + 1, ready_ns + 2))
        post_start, post_end = ((ready_ns + 33 * NS, ready_ns + 60 * NS - 1) if boundary_timing
                                else (ready_ns + 6, ready_ns + 7))
        projection1 = Projection(pre_start, pre_end, 1, ("same",), b"init")
        projection2 = Projection(post_start, post_end, 2, ("same",), b"init")
        samples = iter((Sample(pre_start, pre_end, projection1, not sample_bad),
                        Sample(post_start, post_end, projection2, True)))

        def spawn_fn(binding):
            calls.append("spawn")
            bindings.append(binding)
            if callable(spawn): return spawn(binding)
            if spawn is not None: return spawn
            return SpawnResult("original", original)

        def keeper_factory(child, start, complete):
            keeper_refs.append((child, start, complete))
            return keeper

        def observe(predicate, deadline):
            calls.append(("observe", deadline))
            if ready_delay and len([c for c in calls if isinstance(c, tuple) and c[0] == "observe"]) == 1:
                complete = keeper_refs[0][2]
                clock.value = complete + 36 * NS - 1
                keeper.snapshot.ready_ns = clock.value
                keeper.snapshot.ready_received_ns = clock.value
                keeper.snapshot.close_started_ns = clock.value + (61 * NS if boundary_timing else 8)
                keeper.snapshot.close_completed_ns = clock.value + (70 * NS if boundary_timing else 9)
                # Rebase both mock projections to the delayed ready instant.
                nonlocal_samples[0] = Sample(clock.value + 1, clock.value + 2,
                    Projection(clock.value + 1, clock.value + 2, 1, ("same",), b"init"), True)
                nonlocal_samples[1] = Sample(clock.value + 6, clock.value + 7,
                    Projection(clock.value + 6, clock.value + 7, 2, ("same",), b"init"), True)
            predicate(keeper.snapshot)

        nonlocal_samples = [next(samples), next(samples)]
        def ready_fn(snapshot, _deadline):
            ready_deadlines.append(_deadline)
            calls.append("ready")
            if interrupt_at == "ready":
                raise KeyboardInterrupt("ready interrupted")
            return Ready(snapshot.ready_ns, {"admitted": True})

        def sample_fn(_ready, _deadline):
            calls.append("sample")
            sample = nonlocal_samples.pop(0)
            if interrupt_at == "sample":
                raise SystemExit("sample interrupted")
            if sample_before_invocation:
                start = clock.value - 1
                end = clock.value
                projection = Projection(start, end, sample.evidence.lifecycle_revision,
                                        sample.evidence.stable, sample.evidence.init_bytes)
                sample = Sample(start, end, projection, sample.accepted)
            if collector_wait_after_sample and len([c for c in calls if c == "sample"]) == 2:
                start = clock.value - 1
                end = clock.value
                projection = Projection(start, end, sample.evidence.lifecycle_revision,
                                        sample.evidence.stable, sample.evidence.init_bytes)
                sample = Sample(start, end, projection, sample.accepted)
            if not future_sample_timestamps:
                clock.value = max(clock.value, sample.end_ns)
            return sample

        def fresh_gate(_snapshot, _ready, _deadline):
            calls.append("fresh_gate")
            if expire_at_fresh_gate:
                clock.value = keeper.snapshot.ready_ns + 30 * NS
            return True

        def collector_start(_admission, _deadline):
            calls.append("collector_start")
            if interrupt_at == "collector_start":
                raise KeyboardInterrupt("collector start interrupted")
            start = keeper.snapshot.ready_ns + (
                30 * NS if exact_collector_boundary else
                30 * NS - 1 if boundary_timing else 3)
            clock.value = max(clock.value, start)
            collector_start_times.append(clock.value)

        def collector_finish(_deadline):
            calls.append("collector_finish")
            if interrupt_at == "collector_finish":
                raise SystemExit("collector finish interrupted")
            if expire_at_collector_finish:
                clock.value = keeper_refs[0][2] + 305 * NS
            if invalid_clock_at_collector_finish:
                clock.value = 1
            if collector_finish_error: raise OSError("collector finish failed")
            start = keeper.snapshot.ready_ns + (
                30 * NS if exact_collector_boundary else
                30 * NS - 1 if boundary_timing else 3)
            wait_ns, stdout_eof_ns, stderr_eof_ns = start + 2, start + 1, start + 2
            if future_collector_timestamps:
                wait_ns, stdout_eof_ns, stderr_eof_ns = (
                    keeper.snapshot.ready_ns + 20 * NS,
                    keeper.snapshot.ready_ns + 21 * NS,
                    keeper.snapshot.ready_ns + 22 * NS)
            if collector_wait_after_sample:
                wait_ns, stdout_eof_ns, stderr_eof_ns = (
                    keeper.snapshot.ready_ns + 10,
                    keeper.snapshot.ready_ns + 8,
                    keeper.snapshot.ready_ns + 9)
                clock.value = wait_ns
            elif not invalid_clock_at_collector_finish and not future_collector_timestamps:
                clock.value = max(clock.value, wait_ns, stdout_eof_ns, stderr_eof_ns)
            evidence = CollectorEvidence(start, wait_ns, stdout_eof_ns, stderr_eof_ns,
                                         not collector_bad)
            collector_return_times.append(clock.value)
            collector_receipts.append(evidence)
            return evidence

        def collector_final(_deadline):
            calls.append("collector_finalize")
            if final_interrupt_at == "collector_finalize":
                raise KeyboardInterrupt("collector final interrupted")
            if not collector_finalize: return False
            return True

        def sampler_final(_deadline):
            calls.append("sampler_settled")
            if final_interrupt_at == "sampler_settled":
                raise SystemExit("sampler final interrupted")
            return sampler_settled

        def final_reader(_snapshot, _deadline):
            calls.append("final_receipt")
            return receipt

        def journal(event, _deadline):
            events.append(event)
            if journal_error: raise OSError("journal failed")

        def pair_fn(*args):
            calls.append(("pair", args))
            if pair_refuses: raise CustodyError("injected pair refusal")
            return pair(*args)

        ports = Ports(now_ns=clock, spawn=spawn_fn, keeper_factory=keeper_factory,
            ready=ready_fn, sample=sample_fn, fresh_gate=fresh_gate,
            collector_start=collector_start, collector_finish=collector_finish,
            collector_finalize=collector_final, sampler_settled=sampler_final,
            final_receipt=final_reader, observe_keeper=observe, pair=pair_fn,
            journal=journal)
        supervisor = Supervisor(ports, spec_path="/private/spec",
            expected_parent={"pid": 42}, expected_boot=BOOT,
            expected_groups=(503,), nonce=NONCE)
        return (supervisor, calls, events, keeper, original, bindings, clock,
                ready_deadlines, collector_start_times, collector_return_times,
                collector_receipts)

    def test_healthy_run_uses_bounded_delayed_ready_and_exact_ordered_pair(self):
        run, calls, _events, keeper, original, bindings, clock, ready_deadlines, *_ = self.make_run(ready_delay=True)
        outcome = run.run()
        self.assertEqual(outcome.kind, "confirmed")
        self.assertIs(outcome.original, original)
        self.assertEqual(len([c for c in calls if isinstance(c, tuple) and c[0] == "observe"]), 2)
        complete = run.deadline - 305 * NS
        first_observe = next(c for c in calls if isinstance(c, tuple) and c[0] == "observe")
        self.assertEqual(first_observe[1], complete + 36 * NS)
        self.assertEqual(calls.count("ready"), 1)
        self.assertEqual(ready_deadlines, [keeper.snapshot.ready_ns + 30 * NS])
        pair_call = next(c for c in calls if isinstance(c, tuple) and c[0] == "pair")
        args = pair_call[1]
        self.assertEqual(args[:5], (keeper.snapshot.ready_ns,
            keeper.snapshot.ready_ns + 3, keeper.snapshot.ready_ns + 5,
            keeper.snapshot.ready_ns + 8, keeper.snapshot.ready_ns + 9))
        self.assertEqual(bindings[0].prespawn_ns, keeper.snapshot.ready_ns - 36 * NS + 1)
        self.assertEqual(keeper.stop_calls, 1)
        self.assertGreaterEqual(clock.value, keeper.snapshot.ready_ns)

    def test_exact_pre_thirty_post_sixty_and_close_seventy_boundaries_pass(self):
        run, calls, *_ = self.make_run(boundary_timing=True)
        result = run.run()
        self.assertEqual(result.kind, "confirmed")
        pair_call = next(c for c in calls if isinstance(c, tuple) and c[0] == "pair")
        ready_ns, collector_start, eof, close_start, close_end = pair_call[1][:5]
        self.assertEqual(collector_start, ready_ns + 30 * NS - 1)
        self.assertEqual(pair_call[1][6].end_ns, ready_ns + 60 * NS - 1)
        self.assertEqual(close_end, ready_ns + 70 * NS)
        self.assertEqual(eof, ready_ns + 30 * NS + 1)

        run, calls, _events, keeper, _original, _bindings, _clock, _ready, starts, *_ = self.make_run(exact_collector_boundary=True)
        self.assertEqual(run.run().kind, "adverse_settled")
        self.assertEqual(starts, [keeper.snapshot.ready_ns + 30 * NS])

        # The keeper's close beyond the strict +70 comparison is adverse.
        run, _calls, _events, keeper, *_ = self.make_run(boundary_timing=True)
        keeper.snapshot.close_completed_ns += 1
        self.assertEqual(run.run().kind, "adverse_settled")

        run, calls, *_ = self.make_run(exact_collector_boundary=True)
        result = run.run()
        self.assertEqual(result.kind, "adverse_settled")
        self.assertIn("collector_start", calls)

    def test_pre_call_settled_refusal_is_distinct_from_spawn_uncertainty(self):
        run, calls, *_ = self.make_run(spawn=lambda _binding: SpawnResult(
            "pre_call_refused", None, True))
        result = run.run()
        self.assertEqual(result.kind, "pre_effect_refusal")
        self.assertIsNone(result.original)
        self.assertEqual(calls, ["spawn"])

        run, _calls, _events, _keeper, original, *_ = self.make_run(
            spawn=lambda _binding: (_ for _ in ()).throw(OSError("Popen uncertain")))
        result = run.run()
        self.assertEqual(result.kind, "unresolved")
        self.assertIsNone(result.original)

        run, _calls, _events, _keeper, original, *_ = self.make_run(
            spawn=lambda _binding: SimpleNamespace(kind="original", original=original))
        result = run.run()
        self.assertEqual(result.kind, "unresolved")
        self.assertIs(result.original, original)

    def test_keeper_setup_failure_preserves_original_and_settles_adversely(self):
        run, _calls, _events, keeper, original, *_ = self.make_run(setup_error=OSError("setup"))
        result = run.run()
        self.assertEqual(result.kind, "adverse_settled")
        self.assertIs(result.original, original)
        self.assertIs(result.keeper, keeper)
        self.assertEqual(keeper.stop_calls, 1)
        self.assertFalse(result.collector_attempted)

    def test_collector_failure_still_finalizes_collector_and_sampler_after_stop(self):
        run, calls, _events, keeper, _original, *_ = self.make_run(collector_finish_error=True)
        result = run.run()
        self.assertEqual(result.kind, "adverse_settled")
        self.assertTrue(result.collector_attempted)
        self.assertLess(calls.index("collector_start"), calls.index("collector_finalize"))
        self.assertLess(calls.index("stop"), calls.index("collector_finalize"))
        self.assertLess(calls.index("collector_finalize"), calls.index("sampler_settled"))
        self.assertEqual(keeper.stop_calls, 1)

    def test_exact_close_seventy_and_adverse_fields_do_not_become_healthy(self):
        for kwargs in ({"status": 76}, {"stderr": b"x"}, {"pending": b"x"},
                       {"faults": ("keeper_fault",)}, {"close_reason": "timer"}):
            with self.subTest(kwargs=kwargs):
                run, _calls, _events, keeper, *_ = self.make_run(**kwargs)
                if kwargs.get("close_reason"):
                    keeper.snapshot.close_completed_ns = keeper.snapshot.ready_ns + 70 * NS
                    keeper.snapshot.close_started_ns = keeper.snapshot.ready_ns + 69 * NS
                result = run.run()
                self.assertEqual(result.kind, "adverse_settled")

    def test_pair_refusal_is_failed_settled_and_uses_actual_collector_eofs(self):
        run, calls, *_ = self.make_run(pair_refuses=True)
        result = run.run()
        self.assertEqual(result.kind, "adverse_settled")
        pair_call = next(c for c in calls if isinstance(c, tuple) and c[0] == "pair")
        self.assertEqual(pair_call[1][2], run.pair_inputs[3].stderr_eof_ns)

    def test_status_65_and_missing_or_mismatched_receipt_remain_unresolved(self):
        run, *_ = self.make_run(status=65)
        self.assertEqual(run.run().kind, "unresolved")

        for receipt in (None,
                FinalReceipt(b"bad", NONCE, "wrong-boot", True, True, True),
                FinalReceipt(b"bad", NONCE, BOOT, False, True, True)):
            with self.subTest(receipt=receipt):
                run, *_ = self.make_run(final_receipt=receipt)
                self.assertEqual(run.run().kind, "unresolved")

        run, *_ = self.make_run(bad_digest=True)
        self.assertEqual(run.run().kind, "unresolved")

    def test_collector_and_sampler_and_journal_failures_are_not_silent_success(self):
        run, calls, *_ = self.make_run(collector_finalize=False)
        self.assertEqual(run.run().kind, "unresolved")
        self.assertIn("sampler_settled", calls)

        run, calls, *_ = self.make_run(sampler_settled=False)
        self.assertEqual(run.run().kind, "unresolved")
        self.assertIn("final_receipt", calls)

        run, *_ = self.make_run(journal_error=True)
        self.assertEqual(run.run().kind, "unresolved")

    def test_outer_deadline_is_exactly_spawn_completion_plus_305_and_never_extended(self):
        run, calls, *_ = self.make_run(expire_at_collector_finish=True)
        result = run.run()
        self.assertEqual(result.evidence_deadline_ns, 100 * NS + 305 * NS)
        self.assertEqual(result.kind, "unresolved")
        self.assertEqual(calls.count("collector_start"), 1)
        self.assertNotIn("collector_finalize", calls)

        run, *_ = self.make_run(invalid_clock_at_collector_finish=True)
        self.assertEqual(run.run().kind, "unresolved")

    def test_bad_sample_and_collector_receipt_remain_adverse_separately(self):
        run, *_ = self.make_run(sample_bad=True)
        self.assertEqual(run.run().kind, "adverse_settled")
        run, *_ = self.make_run(collector_bad=True)
        self.assertEqual(run.run().kind, "adverse_settled")

        (run, _calls, _events, keeper, _original, _bindings, _clock, _ready,
         _starts, return_times, receipts) = self.make_run(future_collector_timestamps=True)
        self.assertEqual(run.run().kind, "adverse_settled")
        reported = max(receipts[0].wait_ns, receipts[0].stdout_eof_ns,
                       receipts[0].stderr_eof_ns)
        self.assertLess(reported, keeper.snapshot.ready_ns + 60 * NS)
        self.assertGreater(reported, return_times[0])

        run, *_ = self.make_run(future_sample_timestamps=True)
        self.assertEqual(run.run().kind, "adverse_settled")

    def test_actual_first_sample_invocation_floor_is_enforced(self):
        run, calls, *_ = self.make_run(sample_before_invocation=True)
        result = run.run()
        self.assertEqual(result.kind, "adverse_settled")
        self.assertFalse(result.collector_attempted)
        self.assertNotIn("collector_start", calls)

    def test_collector_wait_must_precede_second_sample(self):
        run, calls, _events, keeper, original, *_ = self.make_run(
            collector_wait_after_sample=True)
        result = run.run()
        self.assertEqual(result.kind, "adverse_settled")
        self.assertIs(result.original, original)
        self.assertIs(result.keeper, keeper)
        self.assertEqual(result.collector_attempted, True)
        self.assertEqual(calls.count("sample"), 2)
        self.assertEqual(keeper.stop_calls, 1)

    def test_fresh_gate_expiry_prevents_collector_marker(self):
        run, calls, *_ = self.make_run(expire_at_fresh_gate=True)
        result = run.run()
        self.assertEqual(result.kind, "adverse_settled")
        self.assertFalse(result.collector_attempted)
        self.assertNotIn("collector_start", calls)

    def test_missing_or_aliased_original_pipes_preserve_without_starting_ports(self):
        cases = (
            {"stdin": object(), "stdout": object()},
            {"stdin": object(), "stdout": object(), "stderr": None},
        )
        for pipes in cases:
            with self.subTest(pipes=tuple(pipes)):
                run, calls, _events, keeper, original, *_ = self.make_run(pipes=pipes)
                result = run.run()
                self.assertEqual(result.kind, "unresolved")
                self.assertIs(result.original, original)
                self.assertIsNone(result.keeper)
                self.assertEqual(result.pipes, tuple(pipes.get(name) for name in
                                 ("stdin", "stdout", "stderr")))
                self.assertEqual(keeper.starts, 0)
                self.assertEqual(calls, ["spawn"])

        shared = object()
        run, calls, _events, _keeper, original, *_ = self.make_run(
            pipes={"stdin": shared, "stdout": shared, "stderr": object()})
        result = run.run()
        self.assertEqual(result.kind, "unresolved")
        self.assertIs(result.original, original)
        self.assertEqual(calls, ["spawn"])

    def test_keyboard_interrupt_and_system_exit_preserve_and_stop_once(self):
        for stage in ("ready", "sample", "collector_start", "collector_finish"):
            with self.subTest(stage=stage):
                run, calls, _events, keeper, original, *_ = self.make_run(
                    interrupt_at=stage)
                result = run.run()
                self.assertEqual(result.kind, "unresolved")
                self.assertIs(result.original, original)
                self.assertIs(result.keeper, keeper)
                self.assertEqual(keeper.stop_calls, 1)
                interrupted_index = calls.index(stage if stage != "sample" else "sample")
                self.assertNotIn("collector_finalize", calls[interrupted_index + 1:])
                self.assertNotIn("sampler_settled", calls[interrupted_index + 1:])
                self.assertNotIn("final_receipt", calls[interrupted_index + 1:])

    def test_finalization_interruptions_do_not_continue_or_retry_effects(self):
        for stage in ("collector_finalize", "sampler_settled"):
            with self.subTest(stage=stage):
                run, calls, _events, keeper, original, *_ = self.make_run(
                    final_interrupt_at=stage)
                result = run.run()
                self.assertEqual(result.kind, "unresolved")
                self.assertIs(result.original, original)
                self.assertIs(result.keeper, keeper)
                self.assertEqual(keeper.stop_calls, 1)
                index = calls.index(stage)
                if stage == "collector_finalize":
                    self.assertNotIn("sampler_settled", calls[index + 1:])
                self.assertNotIn("final_receipt", calls[index + 1:])
                self.assertNotIn("journal", calls[index + 1:])

    def test_stop_failure_is_preserved_and_stop_is_never_retried(self):
        run, calls, _events, keeper, original, *_ = self.make_run(
            stop_error=OSError("stop refused"))
        result = run.run()
        self.assertEqual(result.kind, "unresolved")
        self.assertIs(result.original, original)
        self.assertIs(result.keeper, keeper)
        self.assertEqual(keeper.stop_calls, 1)
        self.assertEqual(calls.count("stop"), 1)

    def test_expired_selection_deadline_does_not_record_collector_attempt(self):
        run, calls, *_ = self.make_run(expire_at_fresh_gate=True)
        outcome = run.run()
        self.assertEqual(outcome.kind, "adverse_settled")
        self.assertFalse(outcome.collector_attempted)
        self.assertNotIn("collector_start", calls)


if __name__ == "__main__":
    unittest.main()
