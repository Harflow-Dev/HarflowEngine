"""Join genuine guardian and collector decoders under one adoption lease."""
import unittest

from d16_runtime.held_writer_committed_transaction import adopt
from d16_runtime.policy import CustodyError
import test_d16_held_writer_committed_guardian_adoption as adoption_tests
from held_writer_guardian_chronology_fixture import SCHEDULE, trace_for_adoption


class GuardianChronologyTests(unittest.TestCase):
    def build(self, *, timestamps=SCHEDULE):
        trace = trace_for_adoption()
        fixture = adoption_tests.CommittedGuardianAdoptionTests()
        _fs, io, context, child, authority, authenticate = fixture.build(
            timestamps=timestamps, collector_trace=trace)
        return trace, io, context, child, authority, authenticate

    def test_matching_real_decoders_join_timing(self):
        trace, io, context, child, authority, authenticate = self.build()
        result = adopt(io, context, child.observation,
            authenticate_artifacts=authenticate, clock_domain=child.clock_domain)
        self.assertIs(trace["adopted_guardian"], authority.result)
        self.assertEqual(trace["adopted_trace"].collector, trace["decoded"].collector)
        self.assertEqual(trace["adopted_trace"].sha256, trace["decoded"].sha256)
        self.assertEqual(result.release.release_proof.disposition.value, 80)

    def test_guardian_final_before_collector_close_completion_refuses(self):
        times = dict(SCHEDULE, final_received_ns=SCHEDULE["ready_ns"] + 100_500_000)
        trace, io, context, child, authority, authenticate = self.build(timestamps=times)
        released = []
        with self.assertRaisesRegex(CustodyError, r"^guardian_chronology:close_order$"):
            released.append(adopt(io, context, child.observation,
                authenticate_artifacts=authenticate, clock_domain=child.clock_domain))
        self.assertIsNotNone(authority.result)
        self.assertIsNotNone(trace.get("adopted_trace"))
        self.assertEqual(released, [])

    def test_guardian_spawn_disagreement_refuses_after_both_decoders(self):
        times = dict(SCHEDULE, spawn_after_ns=SCHEDULE["spawn_after_ns"] + 1)
        trace, io, context, child, authority, authenticate = self.build(timestamps=times)
        released = []
        with self.assertRaisesRegex(CustodyError, r"^guardian_chronology:spawn_after$"):
            released.append(adopt(io, context, child.observation,
                authenticate_artifacts=authenticate, clock_domain=child.clock_domain))
        self.assertIsNotNone(authority.result)
        self.assertIsNotNone(trace.get("adopted_trace"))
        self.assertEqual(released, [])
