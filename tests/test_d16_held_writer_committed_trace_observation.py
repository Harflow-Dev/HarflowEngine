"""Fake-only canonical tests for committed healthy trace observations."""
import json
import unittest
from copy import deepcopy
from dataclasses import replace
from types import SimpleNamespace

from d16_runtime import held_writer_committed_trace_observation as observation
from d16_runtime.held_writer_trace_row import ClockPoint
from d16_runtime.policy import CustodyError
from d16_runtime.held_writer_committed_sample_capture import digest
from d16_runtime.held_writer_held_trace_binding import PairCompletion
from d16_runtime.held_writer_committed_collector_producer import produce_witness
from d16_runtime.held_writer_committed_trace_producer import produce as produce_trace


class CommittedTraceObservationTests(unittest.TestCase):
    def fixture(self):
        from test_d16_held_writer_committed_collector_replay import (
            CommittedCollectorReplayTests, READY_NS,
        )
        (pins, _raw, _transcript, replay_pins, _witnesses, trace_pid, _leaf,
         collector) = CommittedCollectorReplayTests().settled_fixture()
        witness = produce_witness(collector, structural_pins=pins,
                                  replay_pins=replay_pins)
        before = ClockPoint(1_000_000, 1_000_000, 1_000_001, '1970-01-01', 0)
        after = ClockPoint(2_000_000, 2_000_000, 2_000_001, '1970-01-01', 0)
        args = dict(collector_witness=witness, clock_before=before,
            clock_after=after, sample_sha256=('a'*64, 'b'*64), ready_ns=READY_NS,
            collector_start_ns=READY_NS+10, close_started_ns=READY_NS+1_000_000,
            close_completed_ns=READY_NS+2_000_000)
        return pins, replay_pins, args, trace_pid, READY_NS

    def producer_fixture(self, completed=True):
        from test_d16_held_writer_committed_collector_replay import (
            CommittedCollectorReplayTests,
        )
        from test_d16_held_writer_held_trace_binding import HeldTraceBindingTests
        from test_d16_held_writer_committed_sampler_artifact import (
            CommittedSamplerArtifactTests,
        )
        from test_d16_held_writer_committed_sampler import CommittedSamplerTests
        from d16_runtime.held_writer_supervisor import Outcome, Supervisor
        from d16_runtime.held_writer_trace_row import RowProof
        from d16_runtime.held_writer_checkpoint import PairEvidence

        pins, _raw, _transcript, replay_pins, _witnesses, _root, _leaf, collector = (
            CommittedCollectorReplayTests().settled_fixture())
        host, binding, _capture, _inputs = HeldTraceBindingTests().make_binding()
        binding.collector = host.collector = collector
        close_start, close_end = collector.ready_ns+1_000_000, collector.ready_ns+2_000_000
        sampler_fixture, _system, _sampler_pins = CommittedSamplerTests().make_system()
        seeded_pins, sample_capture = CommittedSamplerArtifactTests()._checkpoint_fixture(
            sampler_fixture)
        seeded_pins['roles']['writer']['pid'] = int(collector.trace.registry['trace']['argv'][-1])
        sample_capture['writer_before']['pid'] = seeded_pins['roles']['writer']['pid']
        sample_capture['writer_after']['pid'] = seeded_pins['roles']['writer']['pid']
        descriptor = sample_capture['stdout_descriptor']
        binding_pin = seeded_pins['binding']
        descriptor['path'] = (seeded_pins['state_root']+'/private-payload/'+
            binding_pin['generation']+'/'+binding_pin['task']+'/'+
            binding_pin['attempt']+'/stdout.raw')
        descriptor['device'] = sample_capture['checkpoint']['stdout']['device']
        descriptor['inode'] = sample_capture['checkpoint']['stdout']['inode']
        host.sampling.sampler.pinned = seeded_pins
        host.samples = [(host.samples[0][0], deepcopy(sample_capture), {}),
                        (host.samples[1][0], deepcopy(sample_capture), {})]
        inputs = replace(binding._test_inputs, pinned=seeded_pins,
            pre_capture=deepcopy(sample_capture), post_capture=deepcopy(sample_capture),
            ready_ns=collector.ready_ns,
            collector_start_ns=collector.start_ns, guard_close_start_ns=close_start,
            close_completion_ns=close_end)
        binding.inputs = inputs
        pre, post = binding._test_projections
        binding.proof = RowProof(0, b'', b'', b'', '0'*64, (), (),
                                 PairEvidence(pre, post, ()))
        # The seeded RowProof and test-built completion stand in for a real pair
        # (proved separately) for this component source check only; no row claim.
        binding.capture = binding._capture()
        binding.pair_attempted = True
        if completed:
            objects = (binding.capture, inputs, binding.proof, binding.before, binding.after)
            binding.completion = PairCompletion(*objects, deepcopy(objects))
        snapshot = SimpleNamespace(done=True, wait_status=0, stdout_eof=True,
            stderr_eof=True, faults=(), pending=(), stderr=b'', close_reason='requested',
            close_error=None, close_error_ns=None, ready_ns=collector.ready_ns,
            ready_received_ns=collector.ready_ns+1, close_started_ns=close_start,
            close_completed_ns=close_end,
            final_received_ns=collector.ready_ns+71_000_000_000)
        host.keeper.snapshot = host.final_snapshot = snapshot
        host.original = object()
        ports = binding.ports()
        supervisor = Supervisor(ports, spec_path=host.base,
            expected_parent=host.supervisor_identity, expected_boot=host.boot,
            expected_groups={'gid': 503, 'egid': 503, 'supplementary': ()},
            nonce=host.nonce)
        supervisor.original, supervisor.keeper = host.original, host.keeper
        outcome = Outcome('confirmed', (), host.original, (), host.keeper,
                          False, None)
        supervisor._returned_outcome = outcome
        return pins, replay_pins, host, binding, supervisor, outcome

    def test_roundtrips_real_captured_collector_witness_once_with_linked_facts(self):
        pins, replay_pins, args, trace_pid, ready_ns = self.fixture()
        raw = observation.encode(**args)
        decoded = observation.decode(raw, structural_pins=pins, replay_pins=replay_pins)

        self.assertEqual(decoded.collector.custody.original_pid,
                         trace_pid)
        self.assertEqual(decoded.clock_before, args['clock_before'])
        self.assertEqual(decoded.clock_after, args['clock_after'])
        self.assertEqual(decoded.sample_sha256, args['sample_sha256'])
        self.assertEqual((decoded.ready_ns, decoded.collector_start_ns),
                         (ready_ns, ready_ns+10))
        self.assertEqual((decoded.close_started_ns, decoded.close_completed_ns),
                         (ready_ns+1_000_000, ready_ns+2_000_000))
        self.assertEqual((decoded.close_reason, decoded.close_error,
                          decoded.close_error_ns), ('requested', None, None))
        self.assertRegex(decoded.sha256, r'^[0-9a-f]{64}$')
        document = json.loads(raw)
        self.assertEqual(document['collector_witness']['schema'],
                         'd16-held-collector-evidence-v1')
        self.assertEqual(document['collector_witness']['variant'], 'captured-custody')
        self.assertEqual(raw.count(b'"collector_witness"'), 1)

    def test_producer_accepts_original_settled_source_with_late_final_receipt(self):
        pins, replay_pins, host, binding, supervisor, outcome = self.producer_fixture()
        raw = produce_trace(binding, supervisor, outcome,
            structural_pins=pins, replay_pins=replay_pins)
        decoded = observation.decode(raw, structural_pins=pins, replay_pins=replay_pins)

        self.assertEqual(decoded.close_completed_ns, host.keeper.snapshot.close_completed_ns)
        self.assertGreater(host.final_snapshot.final_received_ns,
                           host.final_snapshot.ready_ns+70_000_000_000)
        self.assertEqual(decoded.sample_sha256, tuple(
            digest(sample[1], pinned=binding.inputs.pinned) for sample in host.samples))

    def refuse(self, fixture, reason):
        pins, replay_pins, _host, binding, supervisor, outcome = fixture
        with self.assertRaisesRegex(CustodyError, 'trace_observation:'+reason):
            produce_trace(binding, supervisor, outcome,
                structural_pins=pins, replay_pins=replay_pins)

    def test_real_pair_sets_one_shot_completion_and_seeded_state_is_refused(self):
        from test_d16_held_writer_held_trace_binding import HeldTraceBindingTests
        _host, binding, _capture, inputs = HeldTraceBindingTests().make_binding()
        self.assertIsNone(binding.completion)
        pre, post = binding._test_projections
        eof = max(binding.collector.trace.registry['trace']['eof_ns'].values())
        binding.ports().pair(inputs.ready_ns, inputs.collector_start_ns, eof,
            inputs.guard_close_start_ns, inputs.close_completion_ns, pre, post)
        done = binding.completion
        self.assertIs(type(done), PairCompletion)
        for name in ('capture', 'inputs', 'proof', 'before', 'after'):
            self.assertIs(getattr(done, name), getattr(binding, name), name)
        self.assertEqual(done.snapshot, (binding.capture, binding.inputs,
            binding.proof, binding.before, binding.after))
        with self.assertRaises(CustodyError):
            binding.pair(inputs.ready_ns, inputs.collector_start_ns, eof,
                inputs.guard_close_start_ns, inputs.close_completion_ns, pre, post)
        self.assertIs(binding.completion, done)
        self.refuse(self.producer_fixture(completed=False), 'pair_completion')

    def test_producer_refuses_post_pair_replacement(self):
        def clock_before(host, binding):
            point = replace(binding.before, wall_us=binding.before.wall_us+1)
            binding.before = point
            binding.inputs = replace(binding.inputs, clock_before=point)

        def clock_after(host, binding):
            point = replace(binding.after, wall_us=binding.after.wall_us+1)
            binding.after = point
            binding.inputs = replace(binding.inputs, clock_after=point)

        def inputs(host, binding):
            host.supervisor_identity['pid'] += 1
            binding.inputs = replace(binding.inputs,
                supervisor_pid=host.supervisor_identity['pid'])

        def proof(host, binding):
            binding.proof = deepcopy(binding.proof)

        def capture(host, binding):
            binding.capture = deepcopy(binding.capture)

        for name, mutate in (('clock_before', clock_before), ('clock_after', clock_after),
                ('inputs', inputs), ('proof', proof), ('capture', capture)):
            with self.subTest(replaced=name):
                fixture = self.producer_fixture()
                mutate(fixture[2], fixture[3])
                self.refuse(fixture, 'completion_identity')

    def test_producer_refuses_mutated_sample_port_and_truncated_sample(self):
        fixture = self.producer_fixture()
        sample = fixture[2].samples[0][1]
        sample['start_ns'] += 1
        self.refuse(fixture, 'retained_capture_inputs')
        fixture = self.producer_fixture()
        fixture[4].p = replace(fixture[4].p, sample=lambda *_args: None)
        self.refuse(fixture, 'host_role_port')
        fixture = self.producer_fixture()
        host = fixture[2]
        host.samples[1] = host.samples[1][:2]
        self.refuse(fixture, 'sample_shape')

    def test_producer_refuses_in_place_mutation_of_retained_values(self):
        def pinned(host, binding):
            binding.inputs.pinned['state_root'] += 'x'

        def capture_field(host, binding):
            binding.inputs.pre_capture['start_ns'] += 1

        def post_field(host, binding):
            binding.inputs.post_capture['end_ns'] += 1

        for name, mutate in (('inputs_pinned', pinned), ('inputs_capture_field', capture_field),
                ('inputs_post_capture_field', post_field)):
            with self.subTest(mutated=name):
                fixture = self.producer_fixture()
                mutate(fixture[2], fixture[3])
                self.refuse(fixture, 'completion_snapshot')

    def test_producer_refuses_non_healthy_code_80_state(self):
        def snapshot(**changes):
            def mutate(host, _outcome):
                host.keeper.snapshot = host.final_snapshot = replace_namespace(
                    host.keeper.snapshot, **changes)
            return mutate

        def replace_namespace(value, **changes):
            return SimpleNamespace(**{**value.__dict__, **changes})

        cases = (('close_reason', snapshot(close_reason='interrupted'), 'keeper_requested_close'),
            ('close_error', snapshot(close_error='boom'), 'keeper_requested_close'),
            ('close_error_ns', snapshot(close_error_ns=1), 'keeper_requested_close'),
            ('keeper_faults', snapshot(faults=('fault',)), 'keeper_clean'),
            ('pending_bytes', snapshot(pending=(b'x',)), 'keeper_clean'),
            ('stderr', snapshot(stderr=b'x'), 'keeper_clean'),
            ('close_start_disagrees', snapshot(close_started_ns=2), 'close_agreement'),
            ('close_end_disagrees', snapshot(close_completed_ns=2), 'close_agreement'))
        for name, mutate, reason in cases:
            with self.subTest(case=name):
                fixture = self.producer_fixture()
                mutate(fixture[2], fixture[5])
                self.refuse(fixture, reason)
        with self.subTest(case='outcome_kind'):
            pins, replay_pins, _host, binding, supervisor, outcome = self.producer_fixture()
            adverse = replace(outcome, kind='unresolved')
            supervisor._returned_outcome = adverse
            with self.assertRaisesRegex(CustodyError, 'confirmed_outcome'):
                produce_trace(binding, supervisor, adverse,
                    structural_pins=pins, replay_pins=replay_pins)
        with self.subTest(case='outcome_not_returned'):
            fixture = self.producer_fixture()
            other = type(fixture[5])(*(getattr(fixture[5], f) for f in
                fixture[5].__dataclass_fields__))
            pins, replay_pins, _host, binding, supervisor, _outcome = fixture
            with self.assertRaisesRegex(CustodyError, 'returned_outcome'):
                produce_trace(binding, supervisor, other,
                    structural_pins=pins, replay_pins=replay_pins)

    def test_mutated_close_reason_is_refused(self):
        _pins, _replay_pins, args, _trace_pid, _ready_ns = self.fixture()
        with self.assertRaises(CustodyError):
            observation.encode(**args, close_reason='interrupted')

    def test_either_clock_point_mutation_is_refused(self):
        _pins, _replay_pins, args, _trace_pid, _ready_ns = self.fixture()
        before_args = dict(args, clock_before=ClockPoint(
            1_000_000, 1_000_000, 1_000_001, '1970-01-02', 0))
        after_args = dict(args, clock_after=ClockPoint(
            2_000_000, 2_000_000, 2_000_001, '1970-01-02', 0))
        for name, changed in (('clock_before', before_args), ('clock_after', after_args)):
            with self.subTest(point=name):
                with self.assertRaises(CustodyError):
                    observation.encode(**changed)

    def test_mutated_sample_digest_and_replay_pin_mismatch_are_refused(self):
        pins, replay_pins, args, _trace_pid, _ready_ns = self.fixture()
        with self.assertRaises(CustodyError):
            observation.encode(**dict(args, sample_sha256=('a'*64, 'g'*64)))
        raw = observation.encode(**args)
        with self.assertRaises(CustodyError):
            observation.decode(raw, structural_pins=pins,
                replay_pins=type(replay_pins)(replay_pins.supervisor,
                    replay_pins.ready_ns+1, replay_pins.guardian_spawn_after_ns))

    def test_outer_failures_use_trace_prefix_and_distinguish_empty_input(self):
        pins, replay_pins, args, _trace_pid, _ready_ns = self.fixture()
        for name, raw, reason in (('empty', b'', 'empty_input'),
                ('oversized', b' '*(observation.CAP+1), 'file_cap'),
                ('extra_key', json.dumps(dict(json.loads(observation.encode(**args)),
                    extra=1), sort_keys=True, separators=(',', ':')).encode(), 'exact_keys')):
            with self.subTest(case=name):
                with self.assertRaisesRegex(CustodyError, 'trace_observation:'+reason):
                    observation.decode(raw, structural_pins=pins, replay_pins=replay_pins)

    def test_outer_duplicate_key_and_oversized_encode_use_trace_prefix(self):
        pins, replay_pins, args, _trace_pid, _ready_ns = self.fixture()
        raw = observation.encode(**args)
        duplicate = raw.replace(b'"ready_ns":', b'"ready_ns":1,"ready_ns":', 1)
        with self.assertRaisesRegex(CustodyError, 'trace_observation:duplicate_key'):
            observation.decode(duplicate, structural_pins=pins, replay_pins=replay_pins)
        nested = json.loads(args['collector_witness'])
        nested['witnesses'] = ''
        pad = observation.CAP - len(json.dumps(nested, sort_keys=True,
            separators=(',', ':')).encode()) - 4
        nested['witnesses'] = 'a'*pad
        big = json.dumps(nested, sort_keys=True, separators=(',', ':')).encode()
        self.assertLessEqual(len(big), observation.CAP)
        with self.assertRaisesRegex(CustodyError, 'trace_observation:file_cap'):
            observation.encode(**dict(args, collector_witness=big))
        self.assertEqual(json.loads(raw)['collector_witness'],
                         json.loads(args['collector_witness']))

    def test_noncanonical_duplicate_and_oversized_outer_bytes_are_refused(self):
        pins, replay_pins, args, _trace_pid, _ready_ns = self.fixture()
        raw = observation.encode(**args)
        with self.assertRaises(CustodyError):
            observation.decode(raw+b' ', structural_pins=pins, replay_pins=replay_pins)
        duplicate = raw.replace(b'"schema":', b'"schema":"d16-held-observation-evidence-v1","schema":', 1)
        with self.assertRaises(CustodyError):
            observation.decode(duplicate, structural_pins=pins, replay_pins=replay_pins)
        with self.assertRaises(CustodyError):
            observation.decode(b' '* (observation.CAP+1), structural_pins=pins,
                               replay_pins=replay_pins)

    def test_nested_original_collector_source_drift_is_refused(self):
        pins, replay_pins, args, _trace_pid, _ready_ns = self.fixture()
        raw = observation.encode(**args)
        document = json.loads(raw)
        document['collector_witness']['structural']['binding']['attempt'] = 'f'*32
        corrupted = json.dumps(document, sort_keys=True, separators=(',', ':'),
                                ensure_ascii=True).encode('ascii')
        with self.assertRaises(CustodyError):
            observation.decode(corrupted, structural_pins=pins, replay_pins=replay_pins)


if __name__ == '__main__':
    unittest.main()
