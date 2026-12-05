"""Offline adversarial tests for committed collector custody replay.

The fixture uses injected process/pipe and metadata transports only. Passing
replay establishes structural transcript consistency, not a lane proof.
"""
import json
import unittest
from dataclasses import replace

from d16_runtime.held_writer_committed_collector_replay import (
    ReplayPins, SupervisorIdentity, Witnesses, replay,
)
from d16_runtime.held_writer_committed_collector_wire import (
    ReplayPins as WireReplayPins, SupervisorIdentity as WireSupervisorIdentity,
    Witnesses as WireWitnesses,
)
from d16_runtime.held_writer_committed_collector_witness import (
    decode as decode_witness,
)
from d16_runtime.held_writer_committed_collector_producer import produce, produce_witness
from d16_runtime.held_writer_collector import PendingWitness
from d16_runtime.held_writer_metadata_record import CensusObservation, MetadataKernelObservation
from d16_runtime.held_writer_owned_metadata_identity import (
    CensusObservation as OwnedCensusObservation,
    MetadataKernelObservation as OwnedMetadataKernelObservation,
)
from d16_runtime.pid_trace_observer import Observer, PS
from d16_runtime.pid_trace_kernel import read as kernel_read
from d16_runtime.policy import CustodyError, Identity
from test_d16_held_writer_committed_collector_capture import (
    BOOT, SUPERVISOR, CollectorFixture,
)

NS = 1_000_000_000
READY_NS = 10_000_000_000
SETTLEMENT_NS = READY_NS + 304 * NS
SPAWN_NS = READY_NS - NS


class CommittedCollectorReplayTests(unittest.TestCase):
    def test_replay_and_owned_metadata_records_are_exact_reexports(self):
        self.assertIs(ReplayPins, WireReplayPins)
        self.assertIs(SupervisorIdentity, WireSupervisorIdentity)
        self.assertIs(Witnesses, WireWitnesses)
        self.assertIs(CensusObservation, OwnedCensusObservation)
        self.assertIs(MetadataKernelObservation, OwnedMetadataKernelObservation)

    def settled_fixture(self, *, growing=False, terminal_status=0, fixture=None,
                        supervisor_birth=(100, 1), trace_span_ns=0):
        fixture = fixture or CollectorFixture()
        BOOT, SUPERVISOR = fixture.boot, fixture.supervisor
        fixture.next_pid = 20_000
        collector = fixture.collector
        trace_pid, leaf_pid = 20_000, 30_000
        supervisor = dict(pid=SUPERVISOR, ppid=1, uid=503,
            birth=list(supervisor_birth), boot=BOOT, path='/usr/bin/python3.13', alive=True)
        census = (f'1 0 0 /sbin/launchd\n'
                  f'{SUPERVISOR} 1 503 /usr/bin/python3.13\n'
                  f'{trace_pid} {SUPERVISOR} 0 /usr/bin/sudo\n'
                  f'{leaf_pid} {trace_pid} 0 /usr/bin/fs_usage\n').encode('ascii')
        root_only_census = (f'1 0 0 /sbin/launchd\n'
            f'{SUPERVISOR} 1 503 /usr/bin/python3.13\n'
            f'{trace_pid} {SUPERVISOR} 0 /usr/bin/sudo\n').encode('ascii')
        final_census = (f'1 0 0 /sbin/launchd\n'
                        f'{SUPERVISOR} 1 503 /usr/bin/python3.13\n').encode('ascii')
        fixture.initial_census = root_only_census if growing else census
        fixture.final_census = census
        fixture.final_census_rows = [dict(pid=1, ppid=0, uid=0, comm='/sbin/launchd'),
            dict(pid=SUPERVISOR, ppid=1, uid=503, comm='/usr/bin/python3.13')]

        kernel_rows = {1: (0, 0, 1, 0), SUPERVISOR: (1, 503, *supervisor_birth),
                       trace_pid: (SUPERVISOR, 0, 30_000+trace_pid, 2),
                       leaf_pid: (trace_pid, 0, 30_000+leaf_pid, 2)}
        self.replace_reader(fixture, growing, (census, root_only_census, final_census),
                            kernel_rows, BOOT)
        self.make_wait_pending(fixture)
        trace = fixture.trace
        collector.ready_ns = READY_NS
        collector.start_ns = fixture.clock_base + 10
        collector.start_post_ns = fixture.clock_base + 20
        collector.admission = {'supervisor': supervisor, 'boot': BOOT}
        collector.observer = Observer({'target': '/scratch/trace'},
                                      exactrecord_reader=kernel_read)
        collector.observer.boot = BOOT
        trace._start('trace', fixture.trace_argv)
        fixture.now_ns.value += trace_span_ns
        while not all(trace.registry['trace']['eof'].values()):
            trace._pump(100.0)
        waiter = trace.retained_waiters['trace']
        self.assertIsNone(waiter.poll())
        collector.bind(100.0)
        self.assertGreaterEqual(len(collector.binding_turns), 1)
        self.assertTrue(all(turn.pending == PendingWitness(trace_pid, (0, 0))
                            for turn in collector.binding_turns))
        fixture.replay_final = True

        # The fixture's first wait is the pending bind witness. The next
        # injected wait is terminal and remains tied to the same original.
        waiter._waitpid = lambda pid, _flags: (pid, terminal_status)
        self.assertEqual(collector.trace.waits(), {'trace': terminal_status >> 8})
        self.assertTrue(collector.finalize(SETTLEMENT_NS / NS))
        self.assertTrue(collector.settled)
        self.assertTrue(collector.final_acceptance.metadata_settled)

        pins = replace(fixture.pins, settlement_deadline_ns=SETTLEMENT_NS)
        self.assertTrue(all(all(record['eof'].values())
                            for record in collector.meta.registry.values()),
                           [(role, record['eof']) for role, record in collector.meta.registry.items()
                            if not all(record['eof'].values())])
        self.assertTrue(all(all(record['eof'].values())
                            for record in collector.meta._receipts.values()),
                           [(role, record['eof']) for role, record in collector.meta._receipts.items()
                            if not all(record['eof'].values())])
        raw = produce(collector, pins=pins)
        from d16_runtime.held_writer_committed_collector_capture import decode_structural
        transcript = decode_structural(raw, pins=pins)
        replay_pins = ReplayPins(
            SupervisorIdentity(
                Identity(SUPERVISOR, *supervisor_birth, BOOT), 1, '/usr/bin/python3.13'),
            READY_NS, READY_NS-NS,
        )
        witnesses = Witnesses(tuple(collector.binding_turns), collector.final_acceptance)
        return pins, raw, transcript, replay_pins, witnesses, trace_pid, leaf_pid, collector

    @staticmethod
    def replace_reader(fixture, growing, censuses, kernel_rows, BOOT):
        # Replace only the injected fake reader's bytes. The real transport,
        # original wait façade, metadata ingress, Observer, and Collector remain
        # the production test path.
        census, root_only_census, final_census = censuses
        original_reader = fixture.meta._native_reader
        def reader(fd, count):
            child = next(row for row in fixture.children.values()
                         if fd in (row.stdout.fd, row.stderr.fd))
            data = original_reader(fd, count)
            if not data:
                return data
            if fd == child.stdout.fd and child.argv == tuple(PS):
                if getattr(fixture, 'replay_final', False):
                    return final_census
                if growing and fixture.ps_calls <= 3:
                    return root_only_census
                return census
            if fd == child.stdout.fd and child.argv == fixture.kernel_argv:
                pid = int(child.input_data[:-1])
                parent, uid, seconds, usec = kernel_rows[pid]
                value = dict(pid=pid, parent=parent, uid=uid, status=1,
                    start_seconds=seconds, start_microseconds=usec, boot=BOOT)
                return b'D16-KERNEL '+json.dumps(value, separators=(',', ':')).encode('ascii')+b'\n'
            return data
        fixture.meta._native_reader = reader
        fixture.collector.original_bindings['meta']['_native_reader'] = reader

    @staticmethod
    def make_wait_pending(fixture):
        collector = fixture.collector
        trace = fixture.trace
        original_factory = trace._wait_factory
        def pending_factory(child):
            waiter = original_factory(child)
            waiter._waitpid = lambda _pid, _flags: (0, 0)
            return waiter
        trace._wait_factory = pending_factory
        collector.original_bindings['trace']['_wait_factory'] = pending_factory

    @staticmethod
    def reencode(raw, mutate):
        document = json.loads(raw.decode('ascii'))
        mutate(document)
        return json.dumps(document, sort_keys=True, separators=(',', ':'),
                          ensure_ascii=True, allow_nan=False).encode('ascii')

    def test_stable_original_metadata_and_witness_replay_is_accepted(self):
        pins, _raw, transcript, replay_pins, witnesses, trace_pid, leaf_pid, _collector = self.settled_fixture()

        outcome = replay(transcript, structural_pins=pins, pins=replay_pins,
                         witnesses=witnesses)

        self.assertEqual(outcome.original_pid, trace_pid)
        self.assertEqual([dict(row)['pid'] for row in outcome.chain],
                         [trace_pid, leaf_pid])
        self.assertEqual(outcome.consumed, len(transcript.metadata))
        self.assertEqual(outcome.convergence, ())
        self.assertNotIn('lane', outcome.__dataclass_fields__)

    def test_convergence_turn_preserves_unresolved_candidates_before_acceptance(self):
        pins, _raw, transcript, replay_pins, witnesses, _root, _leaf, _collector = \
            self.settled_fixture(growing=True)

        self.assertEqual([turn.outcome for turn in witnesses.turns],
                         ['convergence', 'accepted'])
        self.assertGreater(witnesses.turns[0].candidate_end,
                           witnesses.turns[0].candidate_start)
        outcome = replay(transcript, structural_pins=pins, pins=replay_pins,
                         witnesses=witnesses)
        self.assertEqual(outcome.convergence,
                         ('collector_binding_convergence_turn',))
        self.assertTrue(any(dict(row).get('unresolved') is True
                            for row in outcome.candidates))

    def test_nonzero_original_status_remains_custody_only(self):
        pins, _raw, transcript, replay_pins, witnesses, _root, _leaf, _collector = \
            self.settled_fixture(terminal_status=1 << 8)

        outcome = replay(transcript, structural_pins=pins, pins=replay_pins,
                         witnesses=witnesses)

        self.assertEqual(outcome.raw_status, 1 << 8)
        self.assertFalse(hasattr(outcome, 'healthy'))

    def test_structurally_valid_but_changed_trailing_pid1_bookend_refuses_replay(self):
        pins, raw, transcript, replay_pins, witnesses, _root, _leaf, _collector = \
            self.settled_fixture()
        document = json.loads(raw.decode('ascii'))
        row = document['metadata'][-1]
        self.assertEqual(row['request'], b'1\n'.hex())
        stdout = bytes.fromhex(row['streams']['stdout'])
        kernel_row = json.loads(stdout.split(b' ', 1)[1])
        kernel_row['uid'] = 1
        row['streams']['stdout'] = (b'D16-KERNEL '
            + json.dumps(kernel_row, separators=(',', ':')).encode('ascii') + b'\n').hex()
        changed = self.reencode(raw, lambda value: value.update(document))
        from d16_runtime.held_writer_committed_collector_capture import decode_structural
        checked = decode_structural(changed, pins=pins)
        with self.assertRaises(CustodyError):
            replay(checked, structural_pins=pins, pins=replay_pins,
                   witnesses=witnesses)

    def test_cross_serial_kernel_and_ps_rows_are_refused(self):
        pins, raw, transcript, replay_pins, witnesses, _trace_pid, _leaf_pid, _collector = self.settled_fixture()
        document = json.loads(raw.decode('ascii'))
        kernel = next(row for row in document['metadata'] if row['request'] is not None)
        census = next(row for row in document['metadata'] if row['request'] is None)
        kernel['serial'], census['serial'] = census['serial'], kernel['serial']
        # Keep canonical bytes: replay must reject the source ordering itself.
        changed = replace(transcript, raw=json.dumps(
            document, sort_keys=True, separators=(',', ':'), ensure_ascii=True
        ).encode('ascii'))
        with self.assertRaises(CustodyError):
            replay(changed, structural_pins=pins, pins=replay_pins, witnesses=witnesses)

    def test_supervisor_executable_ready_and_deadline_pins_are_independent(self):
        pins, _raw, transcript, replay_pins, witnesses, _trace_pid, _leaf_pid, _collector = self.settled_fixture()
        bad = (
            replace(replay_pins, supervisor=replace(
                replay_pins.supervisor, executable='/tmp/python')),
            replace(replay_pins, ready_ns=READY_NS + 1),
            replace(replay_pins, guardian_spawn_after_ns=SPAWN_NS + 1),
        )
        for candidate in bad:
            with self.subTest(candidate=candidate):
                with self.assertRaises(CustodyError):
                    replay(transcript, structural_pins=pins, pins=candidate,
                           witnesses=witnesses)

    def test_missing_original_pending_witness_is_refused(self):
        pins, _raw, transcript, replay_pins, witnesses, _trace_pid, _leaf_pid, _collector = self.settled_fixture()
        turn = replace(witnesses.turns[0], pending=None)
        with self.assertRaises(CustodyError):
            replay(transcript, structural_pins=pins, pins=replay_pins,
                   witnesses=replace(witnesses, turns=(turn,)))
        stale_pid = replace(witnesses.turns[0], pending=PendingWitness(
            witnesses.turns[0].pending.pid + 1, (0, 0)))
        nonpending = replace(witnesses.turns[0], pending=PendingWitness(
            witnesses.turns[0].pending.pid, (0, 1)))
        for changed in (stale_pid, nonpending):
            with self.subTest(changed=changed.pending):
                with self.assertRaises(CustodyError):
                    replay(transcript, structural_pins=pins, pins=replay_pins,
                           witnesses=replace(witnesses, turns=(changed,)))

    def test_candidate_chain_and_final_known_descendant_tampering_are_refused(self):
        pins, raw, transcript, replay_pins, witnesses, _trace_pid, leaf_pid, _collector = self.settled_fixture()
        changed_candidate = self.reencode(raw, lambda doc: doc['candidates'].clear())
        with self.assertRaises(CustodyError):
            replay(replace(transcript, raw=changed_candidate), structural_pins=pins,
                   pins=replay_pins, witnesses=witnesses)

        changed_final = self.reencode(raw, lambda doc: doc['final_census'].append(
            dict(pid=leaf_pid, ppid=20_000, uid=0,
                 comm='/usr/bin/fs_usage')))
        with self.assertRaises(CustodyError):
            replay(replace(transcript, raw=changed_final), structural_pins=pins,
                   pins=replay_pins, witnesses=witnesses)

        missing_serial = self.reencode(raw, lambda doc: doc['metadata'].pop())
        with self.assertRaises(CustodyError):
            replay(replace(transcript, raw=missing_serial), structural_pins=pins,
                   pins=replay_pins, witnesses=witnesses)
        extra_turn = replace(witnesses, turns=(*witnesses.turns, witnesses.turns[-1]))
        with self.assertRaises(CustodyError):
            replay(transcript, structural_pins=pins, pins=replay_pins,
                   witnesses=extra_turn)

    def test_canonical_custody_codec_roundtrips_actual_collector_witnesses(self):
        pins, _raw, _transcript, replay_pins, witnesses, _root, _leaf, collector = self.settled_fixture()

        raw = produce_witness(collector, structural_pins=pins, replay_pins=replay_pins)
        decoded = decode_witness(raw, structural_pins=pins, replay_pins=replay_pins)

        self.assertEqual(decoded.witnesses, witnesses)
        self.assertEqual(decoded.custody.original_pid, witnesses.turns[0].pending.pid)
        self.assertRegex(decoded.sha256, r'^[0-9a-f]{64}$')
        self.assertIsInstance(decoded.witnesses.turns[0].acceptance_clock, float)
        self.assertEqual(repr(decoded.witnesses.turns[0].acceptance_clock),
                         repr(witnesses.turns[0].acceptance_clock))
        self.assertIsInstance(decoded.witnesses.final.clock, float)
        with self.assertRaises(TypeError):
            produce_witness(collector, structural_pins=pins, replay_pins=replay_pins,
                            witnesses=witnesses)

    def test_witness_codec_rejects_variant_duplicate_keys_and_noncanonical_bytes(self):
        pins, _raw, _transcript, replay_pins, _witnesses, _root, _leaf, collector = self.settled_fixture()
        raw = produce_witness(collector, structural_pins=pins, replay_pins=replay_pins)
        document = json.loads(raw.decode('ascii'))
        document['variant'] = 'captured'
        wrong_variant = json.dumps(document, sort_keys=True, separators=(',', ':')).encode('ascii')
        with self.assertRaises(CustodyError):
            decode_witness(wrong_variant, structural_pins=pins, replay_pins=replay_pins)
        with self.assertRaises(CustodyError):
            decode_witness(raw + b' ', structural_pins=pins, replay_pins=replay_pins)
        duplicate = raw.replace(b'"variant":"captured-custody",',
                                b'"variant":"captured-custody","variant":"captured-custody",', 1)
        with self.assertRaises(CustodyError):
            decode_witness(duplicate, structural_pins=pins, replay_pins=replay_pins)

    def test_witness_producer_rejects_independent_scope_drift(self):
        pins, _raw, _transcript, replay_pins, _witnesses, _root, _leaf, collector = \
            self.settled_fixture()
        supervisor = replay_pins.supervisor
        bad = (
            ('ready', replace(replay_pins, ready_ns=READY_NS + 1),
             pins, 'collector_replay:independent_guardian_ready'),
            ('supervisor_pid', replace(replay_pins, supervisor=replace(
                supervisor, identity=replace(supervisor.identity, pid=SUPERVISOR + 1))),
             pins, 'collector_replay:original_supervisor'),
            ('supervisor_boot', replace(replay_pins, supervisor=replace(
                supervisor, identity=replace(supervisor.identity,
                    boot_uuid='aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa'))),
             pins, 'collector_replay:original_supervisor'),
            ('guardian_spawn_deadline', replace(replay_pins,
                guardian_spawn_after_ns=SPAWN_NS + 1), pins,
             'collector_replay:guardian_derived_custody_deadline'),
            ('guardian_spawn_range', replace(replay_pins,
                guardian_spawn_after_ns=2**63), pins,
             'collector_replay:integer'),
            ('structural_deadline', replay_pins,
             replace(pins, settlement_deadline_ns=pins.settlement_deadline_ns + 1),
             'collector_replay:guardian_derived_custody_deadline'),
        )
        for name, candidate_replay_pins, candidate_structural_pins, reason in bad:
            with self.subTest(name=name):
                with self.assertRaisesRegex(CustodyError, reason):
                    produce_witness(collector,
                        structural_pins=candidate_structural_pins,
                        replay_pins=candidate_replay_pins)


if __name__ == '__main__':
    unittest.main()
