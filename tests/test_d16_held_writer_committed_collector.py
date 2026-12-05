"""Fake-only tests for the settled collector absence evidence codec."""

import json
import unittest

from d16_runtime.held_writer_committed_collector import (
    Binding, decode_absent,
)
from d16_runtime.held_writer_committed_collector_producer import produce_absent
from d16_runtime.policy import CustodyError
from test_d16_held_writer_collector_no_creation import NoCreationTests


PACKET = 'a' * 64
LANE_NONCE = 'b' * 32
ATTEMPT = 'c' * 32
CASE_NONCE = 'a' * 32
BOOT = '12345678-1234-1234-1234-123456789abc'


class CommittedCollectorTests(unittest.TestCase):
    def setUp(self):
        self.binding = Binding(PACKET, LANE_NONCE, ATTEMPT, BOOT, CASE_NONCE)

    def absent(self):
        # Return the actual NoCreation instance created by the fixture.
        trace_context = NoCreationTests()._trace_context()
        receipt, _supervisor, _host, _trace, outcome = trace_context
        return receipt, outcome

    def test_producer_consumes_exact_wrapped_no_creation_and_round_trips(self):
        no_creation, outcome = self.absent()

        raw = produce_absent(no_creation, outcome, self.binding)
        decoded = decode_absent(raw, expected=self.binding)

        self.assertEqual(decoded.route, 'no_selection')
        self.assertFalse(decoded.collector_attempted)
        with self.assertRaises(CustodyError):
            produce_absent(no_creation, outcome, self.binding)

    def test_producer_rejects_unwrapped_or_copied_no_creation_authority(self):
        no_creation, outcome = self.absent()
        no_creation.trace_binding = None
        with self.assertRaisesRegex(CustodyError, 'selected_original_noncreation'):
            produce_absent(no_creation, outcome, self.binding)

        no_creation, outcome = self.absent()
        copied = type(outcome)(outcome.kind, outcome.reasons, outcome.original,
            outcome.pipes, outcome.keeper, outcome.collector_attempted,
            outcome.evidence_deadline_ns)
        with self.assertRaises(CustodyError):
            produce_absent(no_creation, copied, self.binding)

    def test_decoder_rejects_context_route_shape_duplicate_and_captured_variant(self):
        no_creation, outcome = self.absent()
        raw = produce_absent(no_creation, outcome, self.binding)
        document = json.loads(raw)

        wrong_context = dict(document)
        wrong_context['binding'] = dict(document['binding'], attempt='e' * 32)
        with self.assertRaisesRegex(CustodyError, 'independent_binding'):
            decode_absent(self.encode(wrong_context), expected=self.binding)

        wrong_route = json.loads(raw)
        wrong_route['receipt']['collector_attempted'] = True
        with self.assertRaisesRegex(CustodyError, 'absence_route'):
            decode_absent(self.encode(wrong_route), expected=self.binding)

        missing_field = json.loads(raw)
        missing_field['receipt'].pop('route')
        with self.assertRaisesRegex(CustodyError, 'receipt_keys'):
            decode_absent(self.encode(missing_field), expected=self.binding)

        captured = json.loads(raw)
        captured['variant'] = 'captured'
        with self.assertRaisesRegex(CustodyError, 'absence_disposition'):
            decode_absent(self.encode(captured), expected=self.binding)

        duplicated = raw.replace(b'"schema":', b'"schema":"duplicate","schema":', 1)
        with self.assertRaisesRegex(CustodyError, 'duplicate_key'):
            decode_absent(duplicated, expected=self.binding)

    def test_binding_requires_distinct_case_and_lane_nonces(self):
        no_creation, outcome = self.absent()
        bad = Binding(PACKET, LANE_NONCE, ATTEMPT, BOOT, LANE_NONCE)

        with self.assertRaisesRegex(CustodyError, 'distinct_case_lane_nonce'):
            produce_absent(no_creation, outcome, bad)

    @staticmethod
    def encode(document):
        return json.dumps(document, sort_keys=True, separators=(',', ':')).encode('ascii')


if __name__ == '__main__':
    unittest.main()
