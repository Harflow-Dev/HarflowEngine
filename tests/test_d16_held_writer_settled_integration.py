"""Offline integration of one settled healthy run through the committed lane bridge.

One simulated run feeds both committed producers; the authority callback runs
the cross-artifact agreement check before the lane releases anything.
Cleanup that is not confirmed is covered by the bridge tests: a missing child
EOF never opens the artifacts, and an adoption audit short write keeps the lock
and skips the native audit (test_d16_held_writer_committed_lane_bridge).
"""
import json
import unittest
from dataclasses import replace
from types import SimpleNamespace

import held_writer_settled_fixture as fixture
import test_d16_held_writer_committed_lane_bridge as bridge_module
from test_d16_held_writer_exact_collector_support import (
    SUPERVISOR_BIRTH, SUPERVISOR_PID, claimed_collector_wait,
    assert_claim_mismatches, assert_exact_join, expected_from_agreement,
)
from test_d16_held_writer_committed_sample_capture import codec as sample_codec

from d16_runtime.held_writer_held_trace_binding import PairCompletion
from d16_runtime.held_writer_settled_agreement import AgreementPins, verify_handoff
from d16_runtime.policy import CustodyError

NATIVE_STEPS = (('native_audit', 'persist_audit'), ('unlink', 'unlink_holder'),
                ('rmdir', 'remove_directory'))


def mutated_witness_trace(run, *, attempt=None, final=None):
    outer = json.loads(run.raw_trace)
    witness = outer['collector_witness']
    if attempt is not None:
        witness['structural']['binding']['attempt'] = attempt
    if final:
        witness['witnesses']['final'].update(final)
    raw_witness = json.dumps(witness, sort_keys=True, separators=(',', ':'),
                             ensure_ascii=True, allow_nan=False).encode('ascii')
    return fixture.reencode_trace(run, collector_witness=raw_witness)


def foreign_writer_witness(run, writer_pid):
    collector_fixture = fixture.capture_tests.CollectorFixture(boot=fixture.BOOT,
        supervisor=run.pins.trace_replay.supervisor.identity.pid, writer=writer_pid,
        clock_base=fixture.READY_NS + fixture.COLLECTOR_BASE_NS,
        trace_stdout=fixture._trace_stdout(run.host, writer_pid))
    collector_fixture.pins = replace(collector_fixture.pins,
                                     binding=run.pins.trace_structural.binding)
    identity = run.pins.trace_replay.supervisor.identity
    result = fixture.replay_tests.CommittedCollectorReplayTests().settled_fixture(
        fixture=collector_fixture, trace_span_ns=fixture.TRACE_SPAN_NS,
        supervisor_birth=(identity.start_seconds, identity.start_microseconds))
    structural, _raw, _transcript, replay_pins, _w, _root, _leaf, collector = result
    witness = fixture.produce_witness(collector, structural_pins=structural,
                                      replay_pins=replay_pins)
    return fixture.reencode_trace(run, collector_witness=witness), structural


class SettledIntegrationTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.healthy = fixture.build_run()
        cls.bridge_tests = bridge_module.CommittedLaneBridgeTests()

    def execute(self, evidence, pins=None, *, claimed_wait=None,
                child_pid=SUPERVISOR_PID, child_birth=SUPERVISOR_BIRTH):
        """Run the bridge with the agreement check as the authority callback."""
        if claimed_wait is None:
            claimed_wait = claimed_collector_wait(self.healthy.pins.sampler.boot)
        f, _fs, _binding, io, _timeline = self.bridge_tests.run_committed(
            evidence=evidence, child_pid=child_pid, child_birth=child_birth,
            collector_wait=claimed_wait)
        log = SimpleNamespace(events=[], held={}, entered=0, error=None,
                              agreement=None, expected=None, provider=[])
        def completed(event):
            log.events.append(event)
            log.held[event] = (f.native.lock is not None and not f.native.unlink_attempted
                               and not f.native.rmdir_attempted and not f.native.removed)
        publish = io.publish
        def record_publish(role, raw):
            receipt = publish(role, raw)
            if role == 'adoption':
                completed('adoption_audit')
            return receipt
        io.publish = record_publish
        for event, method in NATIVE_STEPS:
            setattr(f.native, method, self.recording(f, method, event, completed))
        def provider(_context, _lock, child):
            log.provider.append((f.child.original_wait, f.child.observation, child))
            return io
        def authority(context, receipts, linked, observation):
            log.entered += 1
            try:
                agreement = verify_handoff(io, context, receipts, linked, observation,
                    pins=pins or self.healthy.pins)
            except CustodyError as exc:
                log.error = exc
                raise
            log.agreement = agreement
            log.events.append('agreement')
            log.expected = expected_from_agreement(f.expected, agreement)
            return log.expected
        try:
            result = self.bridge_tests.bridge(f, provider, authority)(f.spec)
        except BaseException:
            f.close()
            raise
        return f, result, log

    @staticmethod
    def recording(f, method, event, completed):
        original = getattr(f.native, method)
        def wrapped(*args, **kwargs):
            outcome = original(*args, **kwargs)
            if outcome is True:
                completed(event)
            return outcome
        return wrapped

    def assert_refused(self, evidence, reason, pins=None, *, claimed_wait=None,
                       error_prefix='settled_agreement:', expected_events=()):
        f, result, log = self.execute(evidence, pins, claimed_wait=claimed_wait)
        try:
            self.assertEqual(log.entered, 1)
            expected_error = (error_prefix + reason,)
            actual_error = log.error.args if log.error is not None else result.raw.exception.args
            self.assertEqual(actual_error, expected_error)
            self.assertEqual(result.raw.exception.args, expected_error)
            self.assertIsNone(result.proof)
            self.assertEqual(log.events, list(expected_events))
            self.assertIsNotNone(f.native.lock)
            self.assertFalse(f.native.audit_attempted)
            self.assertFalse(f.native.unlink_attempted)
            self.assertFalse(f.native.rmdir_attempted)
            self.assertFalse(f.native.removed)
        finally:
            f.close()

    def test_healthy_run_agrees_then_releases_the_lane_in_order(self):
        completion = self.healthy.binding.completion
        self.assertIsInstance(completion, PairCompletion)
        self.assertIs(completion.proof, self.healthy.binding.proof)
        f, result, log = self.execute(fixture.evidence(self.healthy))
        try:
            self.assertIsNotNone(result.proof, repr(result.raw.exception))
            self.assertEqual(log.entered, 1)
            self.assertEqual(log.events, ['agreement', 'adoption_audit', 'native_audit',
                                          'unlink', 'rmdir'])
            self.assertTrue(log.held['adoption_audit'])
            self.assertTrue(log.held['native_audit'])
            ((wait, observation, _child),) = log.provider
            self.assertIs(wait, f.child.original_wait)
            self.assertIsNotNone(wait)
            self.assertGreater(observation.stdout_eof_ns, 0)
            self.assertGreater(observation.stderr_eof_ns, 0)
            self.assertTrue(f.native.removed)
            self.assertEqual(f.native.post_rmdir_state, 'absent')
            self.assertTrue(result.proof.publication.name_absent)
            assert_exact_join(self, log, fixture.BOOT)
        finally:
            f.close()

    def test_real_pair_orders_the_trace_between_both_checkpoints(self):
        inputs = self.healthy.binding.inputs
        proof = self.healthy.binding.proof
        self.assertLess(proof.checkpoints.pre.end_ns, inputs.collector_start_ns)
        self.assertLess(proof.checkpoints.post.start_ns, inputs.guard_close_start_ns)
        self.assertEqual(self.healthy.binding.completion.inputs, inputs)

    def test_trace_encoder_reproduces_the_real_producer_bytes(self):
        self.assertEqual(fixture.reencode_trace(self.healthy), self.healthy.raw_trace)

    def test_disagreeing_artifacts_are_refused_before_any_release(self):
        run = self.healthy
        document = json.loads(run.raw_sampler)
        document['checkpoints'][1] = self.shifted_capture(document['checkpoints'][1])
        shifted = json.dumps(document, sort_keys=True, separators=(',', ':'),
                             ensure_ascii=True, allow_nan=False).encode('ascii')
        other = fixture.build_run(supervisor_start=(2001, 1), like=run)
        cases = (
            ('different valid capture', fixture.evidence(run, raw_sampler=shifted),
             'sample_digests', None),
            ('swapped trace digests', fixture.evidence(run, raw_trace=fixture.reencode_trace(
                run, sample_sha256=run.trace_args['sample_sha256'][::-1])),
             'sample_digests', None),
            ('post ends at close start', fixture.evidence(run, raw_trace=fixture.reencode_trace(
                run, close_started_ns=run.post_end_ns)), 'post_before_close', None),
            ('post ends after close start', fixture.evidence(run, raw_trace=fixture.reencode_trace(
                run, close_started_ns=run.post_end_ns - 1)), 'post_before_close', None),
            ('disagreeing ready pins', fixture.evidence(run), 'ready_pin',
             fixture.with_pins(run, start_ns=run.pins.sampler.start_ns + 1)),
            ('other supervisor', fixture.evidence(run, raw_sampler=other.raw_sampler),
             'supervisor_identity', AgreementPins(run.pins.trace_structural,
                run.pins.trace_replay, other.pins.sampler, other.pins.sampler_checkpoint)),
        )
        for name, evidence, reason, pins in cases:
            with self.subTest(name):
                self.assert_refused(evidence, reason, pins)

    def test_collector_binding_and_result_disagreements_refuse_before_release(self):
        run = self.healthy
        foreign_attempt = ('e' if fixture.ATTEMPT[0] != 'e' else 'f') + fixture.ATTEMPT[1:]
        foreign_attempt_trace = mutated_witness_trace(run, attempt=foreign_attempt)
        foreign_attempt_pins = replace(run.pins.trace_structural,
            binding=replace(run.pins.trace_structural.binding, attempt=foreign_attempt))
        foreign_writer_pid = run.pins.sampler_checkpoint['roles']['writer']['pid'] + 1
        foreign_writer_trace, foreign_writer_pins = foreign_writer_witness(run, foreign_writer_pid)
        cases = (
            ('coherently different attempt', fixture.evidence(run,
                raw_trace=foreign_attempt_trace), 'collector_binding',
             replace(run.pins, trace_structural=foreign_attempt_pins)),
            ('coherently different collector writer', fixture.evidence(run,
                raw_trace=foreign_writer_trace), 'collector_writer',
             replace(run.pins, trace_structural=foreign_writer_pins)),
            ('replayed unhealthy collector result', fixture.evidence(run,
                raw_trace=mutated_witness_trace(run, final={'metadata_valid': False})),
             'collector_result', None),
            ('capture failure alone', fixture.evidence(run,
                raw_trace=mutated_witness_trace(run, final={'capture_failed': True})),
             'collector_capture_failed', None),
        )
        for name, evidence, reason, pins in cases:
            with self.subTest(name):
                self.assert_refused(evidence, reason, pins)

    def test_coherent_foreign_supervisor_birth_refuses_against_original_child(self):
        foreign = fixture.build_run(supervisor_start=(2001, 1), like=self.healthy)
        self.assert_refused(fixture.evidence(foreign), 'collector_supervisor_identity',
                            foreign.pins)

    def test_lane_collector_claim_must_match_authenticated_wait_before_release(self):
        assert_claim_mismatches(self, self, fixture.evidence(self.healthy), fixture.BOOT)

    def shifted_capture(self, text):
        """A valid capture that differs from the one the trace digested."""
        pinned = self.healthy.pins.sampler_checkpoint
        capture = sample_codec.decode(text.encode('ascii'), pinned=pinned).capture
        capture['end_ns'] += 1
        return sample_codec.encode(capture, pinned=pinned).decode('ascii')


if __name__ == '__main__':
    unittest.main()
