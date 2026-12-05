"""Offline tests for Result reconstructed from captured collector evidence.

The shared fixture directly seeds the retained collector lifecycle rather than
calling its acquisition entry point. These tests mark that captured route as
attempted before comparing the eight predicates; this is fixture accounting,
not evidence of live authority.
"""
import json
import unittest
from dataclasses import replace

from d16_runtime.held_writer_committed_collector_producer import produce_witness
from d16_runtime.held_writer_committed_collector_witness import decode
from d16_runtime.held_writer_collector_turn import Result
from d16_runtime.policy import CustodyError
import held_writer_settled_fixture
import test_d16_held_writer_committed_collector_replay as replay_fixtures


PREDICATES = ('attempted', 'creation_attempted', 'acquired', 'bound', 'raw_valid',
              'metadata_valid', 'custody_settled', 'ready_adverse')
NS = 1_000_000_000


class CollectorResultTests(unittest.TestCase):
    def captured(self, terminal_status=0):
        fixture = replay_fixtures.CommittedCollectorReplayTests()
        pins, _raw, _transcript, replay_pins, _witnesses, *_rest, collector = \
            fixture.settled_fixture(terminal_status=terminal_status)
        # settled_fixture exercises the real collector primitives but seeds its
        # retained child directly, so these two lifecycle facts are represented
        # explicitly for the captured-route predicate comparison.
        collector.attempted = True
        collector.creation_attempted = True
        raw = produce_witness(collector, structural_pins=pins,
                              replay_pins=replay_pins)
        return fixture, pins, replay_pins, collector, raw

    @staticmethod
    def reencode(raw, mutation):
        document = json.loads(raw.decode('ascii'))
        mutation(document)
        return json.dumps(document, sort_keys=True, separators=(',', ':'),
                          ensure_ascii=True, allow_nan=False).encode('ascii')

    @staticmethod
    def decoded(raw, pins, replay_pins):
        return decode(raw, structural_pins=pins, replay_pins=replay_pins)

    def assert_predicates_match(self, collector, result):
        expected = collector.result()
        self.assertEqual(tuple(getattr(result, key) for key in PREDICATES),
                         tuple(getattr(expected, key) for key in PREDICATES))

    def test_healthy_and_nonzero_wait_predicates_match_same_collector(self):
        for status, expected_raw_valid in ((0, True), (1 << 8, False)):
            with self.subTest(status=status):
                _fixture, pins, replay_pins, collector, raw = self.captured(status)
                result = self.decoded(raw, pins, replay_pins).result
                self.assert_predicates_match(collector, result)
                self.assertEqual(result.raw_valid, expected_raw_valid)
                self.assertEqual(result.ready_adverse, not expected_raw_valid)

    def test_registered_wait_and_eof_obey_sixty_second_boundary(self):
        _fixture, pins, replay_pins, _collector, raw = self.captured()
        original_stamps = json.loads(raw.decode('ascii'))['structural']['root']['original']
        for stamp, delta in (('wait', 0), ('wait', -1), ('eof', 0), ('eof', -1)):
            with self.subTest(stamp=stamp, delta=delta):
                def at_boundary(document):
                    root = document['structural']['root']
                    ready_ns = document['structural']['ready_ns']
                    boundary = ready_ns + 60 * NS
                    registered = boundary + delta
                    if stamp == 'wait':
                        root['registry']['wait_ns'] = registered
                    else:
                        root['registry']['eof_ns']['stdout'] = registered
                    final = document['witnesses']['final']
                    final['clock'] = {'kind': 'float', 'value': repr(registered / NS + 1)}

                changed = self.reencode(raw, at_boundary)
                document = json.loads(changed.decode('ascii'))
                root = document['structural']['root']
                boundary = document['structural']['ready_ns'] + 60 * NS
                registered = (root['registry']['wait_ns'] if stamp == 'wait'
                              else root['registry']['eof_ns']['stdout'])
                original = (root['original']['wait_ns'] if stamp == 'wait'
                            else root['original']['eof_ns']['stdout'])
                self.assertEqual(registered, boundary + delta)
                original_expected = (original_stamps['wait_ns'] if stamp == 'wait'
                                     else original_stamps['eof_ns']['stdout'])
                self.assertEqual(original, original_expected)
                result = self.decoded(changed, pins, replay_pins).result
                self.assertEqual(result.raw_valid, delta == -1)
                self.assertEqual(result.ready_adverse, delta == 0)

    def test_metadata_loss_alone_does_not_mark_raw_capture_adverse(self):
        _fixture, pins, replay_pins, _collector, raw = self.captured()
        changed = self.reencode(raw, lambda doc: doc['witnesses']['final']
                                .update(metadata_loss='synthetic metadata loss'))
        result = self.decoded(changed, pins, replay_pins).result
        self.assertTrue(result.raw_valid)
        self.assertFalse(result.metadata_valid)
        self.assertFalse(result.ready_adverse)

    def test_stderr_and_diagnostics_are_reflected_in_independent_predicates(self):
        _fixture, pins, replay_pins, collector, _raw = self.captured()
        collector.trace.raw['trace_stderr'] = b'collector diagnostic\n'
        stderr_raw = produce_witness(collector, structural_pins=pins,
                                     replay_pins=replay_pins)
        stderr_result = self.decoded(stderr_raw, pins, replay_pins).result
        self.assertFalse(stderr_result.raw_valid)
        self.assertTrue(stderr_result.ready_adverse)

        _fixture, pins, replay_pins, _collector, raw = self.captured()
        diagnostic_raw = self.reencode(raw, lambda doc: doc['witnesses']['final']
                                       .update(diagnostics=['synthetic diagnostic']))
        diagnostic_result = self.decoded(diagnostic_raw, pins, replay_pins).result
        self.assertTrue(diagnostic_result.raw_valid)
        self.assertTrue(diagnostic_result.ready_adverse)

    def test_permitted_loss_flags_reduce_result_and_invalid_custody_refuses(self):
        _fixture, pins, replay_pins, _collector, raw = self.captured()

        def lost(document):
            document['witnesses']['final']['trace_loss'] = 'synthetic trace loss'
            document['witnesses']['final']['metadata_loss'] = 'synthetic metadata loss'

        result = self.decoded(self.reencode(raw, lost), pins, replay_pins).result
        self.assertFalse(result.raw_valid)
        self.assertFalse(result.metadata_valid)
        self.assertTrue(result.ready_adverse)

        def unsettled(document):
            document['witnesses']['final']['settled'] = False

        with self.assertRaises(CustodyError):
            self.decoded(self.reencode(raw, unsettled), pins, replay_pins)

    def test_trace_decoder_propagates_reconstructed_collector_result(self):
        run = held_writer_settled_fixture.build_run()
        decoded = held_writer_settled_fixture.trace_observation.decode(
            run.raw_trace, structural_pins=run.pins.trace_structural,
            replay_pins=run.pins.trace_replay)
        result = decoded.collector.result
        self.assertIsInstance(result, Result)
        self.assertEqual(tuple(getattr(result, key) for key in PREDICATES),
                         (True, True, True, True, True, True, True, False))


if __name__ == '__main__':
    unittest.main()
