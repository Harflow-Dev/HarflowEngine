"""Synthetic tests for transferable held-writer creation evidence."""

import hashlib
import json
import unittest
from dataclasses import replace
from unittest.mock import patch

from d16_runtime.held_writer_creation_wire import Reopened, compare, decode, encode
from d16_runtime.policy import CustodyError
from tests.test_d16_held_writer_creation_facts import ATTEMPT, prepared_projection
from tests.test_d16_held_writer_private_claim import binding as private_binding


def _wire(record):
    return json.dumps(record, sort_keys=True, separators=(",", ":"),
                      ensure_ascii=True).encode("ascii")


def _reopened(receipt, *, claim_bytes=None, spec_bytes=None, marker_bytes=None,
              parent_identity=None, claim_identity=None, case_identity=None,
              recorder_identity=None):
    return Reopened(
        receipt.parent_identity if parent_identity is None else parent_identity,
        receipt.claim_identity if claim_identity is None else claim_identity,
        receipt.case_identity if case_identity is None else case_identity,
        receipt.recorder_identity if recorder_identity is None else recorder_identity,
        receipt.claim_bytes if claim_bytes is None else claim_bytes,
        receipt.spec_bytes if spec_bytes is None else spec_bytes,
        receipt.case_nonce.encode("ascii") if marker_bytes is None else marker_bytes,
    )


class CreationWireTests(unittest.TestCase):
    def setUp(self):
        self.fixture, self.guard, self.initialized, self.projector = prepared_projection()
        self.receipt = self.projector.project(
            self.fixture.context, self.initialized, attempt=ATTEMPT,
            packet_sha256=self.fixture.binding.packet_sha256,
            lane_nonce=self.fixture.binding.lane_nonce,
            boot=self.fixture.binding.boot,
        )
        self.raw = encode(self.projector, self.receipt)
        self.reopened = _reopened(self.receipt)

    def test_real_synthetic_receipt_transfers_and_compares_independent_reopen(self):
        record = decode(self.raw)
        self.assertEqual(record["schema"], "d16-held-creation-v1")
        self.assertEqual(record["attempt"], ATTEMPT)
        result = compare(self.raw, binding=self.fixture.binding, attempt=ATTEMPT,
                         reopened=self.reopened)
        self.assertEqual(result.creation_sha256, hashlib.sha256(self.raw).hexdigest())

    def test_encoder_requires_the_original_successful_projector_and_receipt(self):
        copied_receipt = replace(self.receipt)
        with self.assertRaises(CustodyError):
            encode(self.projector, copied_receipt)

        unused = prepared_projection()[3]
        with self.assertRaises(CustodyError):
            encode(unused, self.receipt)

        self.projector.refusal = RuntimeError("refused")
        with self.assertRaises(CustodyError):
            encode(self.projector, self.receipt)

    def test_independently_reopened_claim_and_spec_must_match_even_with_rehashed_wire(self):
        for name, altered in (("claim", self.reopened.claim_bytes + b"x"),
                              ("spec", self.reopened.spec_bytes + b"x")):
            with self.subTest(name=name):
                record = dict(decode(self.raw))
                record[name + "_size"] = len(altered)
                record[name + "_sha256"] = hashlib.sha256(altered).hexdigest()
                reopened = replace(self.reopened, **{name + "_bytes": altered})
                with self.assertRaises(CustodyError):
                    compare(_wire(record), binding=self.fixture.binding,
                            attempt=ATTEMPT, reopened=reopened)

    def test_independent_context_and_case_marker_are_bound(self):
        for wrong_binding in (replace(self.fixture.binding, session="other-session"),
                              replace(self.fixture.binding, boot="87654321-4321-4321-8321-cba987654321"),
                              replace(self.fixture.binding, packet_sha256="f" * 64)):
            with self.subTest(binding=wrong_binding):
                with self.assertRaises(CustodyError):
                    compare(self.raw, binding=wrong_binding, attempt=ATTEMPT,
                            reopened=self.reopened)
        with self.assertRaises(CustodyError):
            compare(self.raw, binding=self.fixture.binding, attempt="2" * 32,
                    reopened=self.reopened)

        changed_wire = dict(decode(self.raw), boot="87654321-4321-4321-8321-cba987654321")
        with self.assertRaises(CustodyError):
            compare(_wire(changed_wire), binding=self.fixture.binding, attempt=ATTEMPT,
                    reopened=self.reopened)

        changed_nonce = ("0" if self.receipt.case_nonce[0] != "0" else "1") + self.receipt.case_nonce[1:]
        for marker in (changed_nonce.encode(), self.receipt.case_nonce.encode() + b"\n",
                       b"../" + b"0" * 29):
            with self.subTest(marker=marker):
                with self.assertRaises(CustodyError):
                    compare(self.raw, binding=self.fixture.binding, attempt=ATTEMPT,
                            reopened=replace(self.reopened, marker_bytes=marker))

    def test_reopened_identity_requires_exact_role_mode_uid_and_nonaliased_inode(self):
        for identity in ((True, 200, 503, 0o40700), (1, 200, 503.0, 0o40700),
                         (1, 200, 502, 0o40700), (1, 200, 503, 0o100700),
                         self.receipt.parent_identity):
            with self.subTest(identity=identity):
                with self.assertRaises(CustodyError):
                    compare(self.raw, binding=self.fixture.binding, attempt=ATTEMPT,
                            reopened=replace(self.reopened, case_identity=identity))

        for role in ("claim", "recorder"):
            with self.subTest(role=role):
                with self.assertRaises(CustodyError):
                    compare(self.raw, binding=self.fixture.binding, attempt=ATTEMPT,
                            reopened=replace(self.reopened,
                                **{role + "_identity": self.receipt.case_identity}))

    def test_renamed_wire_and_independent_binding_names_must_match(self):
        renamed_wire = dict(decode(self.raw), case_name="case-substituted")
        with self.assertRaises(CustodyError):
            compare(_wire(renamed_wire), binding=self.fixture.binding, attempt=ATTEMPT,
                    reopened=self.reopened)

        renamed_binding = replace(self.fixture.binding, claim_name="claim-substituted")
        with self.assertRaises(CustodyError):
            compare(self.raw, binding=renamed_binding, attempt=ATTEMPT,
                    reopened=self.reopened)

    def test_missing_wrong_and_foreign_parent_evidence_refuse(self):
        for binding in (None, object()):
            with self.subTest(binding=type(binding).__name__):
                with self.assertRaises(CustodyError):
                    compare(self.raw, binding=binding, attempt=ATTEMPT,
                            reopened=self.reopened)
        for reopened in (None, object()):
            with self.subTest(reopened=type(reopened).__name__):
                with self.assertRaises(CustodyError):
                    compare(self.raw, binding=self.fixture.binding, attempt=ATTEMPT,
                            reopened=reopened)

        foreign_parent = (self.receipt.parent_identity[0],
                          self.receipt.parent_identity[1] + 900, 503, 0o40700)
        foreign_wire = dict(decode(self.raw), parent_identity=list(foreign_parent))
        foreign_reopened = replace(self.reopened, parent_identity=foreign_parent)
        with self.assertRaises(CustodyError):
            compare(_wire(foreign_wire), binding=self.fixture.binding, attempt=ATTEMPT,
                    reopened=foreign_reopened)

    def test_attempt_and_wire_numeric_fields_reject_string_case_and_float_aliases(self):
        for attempt in (None, 123, "A" * 32):
            with self.subTest(attempt=attempt):
                with self.assertRaises(CustodyError):
                    compare(self.raw, binding=self.fixture.binding, attempt=attempt,
                            reopened=self.reopened)

        record = dict(decode(self.raw))
        for key, value in (("parent_identity", [record["parent_identity"][0],
                                                  float(record["parent_identity"][1]),
                                                  503, 0o40700]),
                           ("claim_identity", [record["claim_identity"][0],
                                                record["claim_identity"][1],
                                                503.0, 0o100600]),
                           ("claim_size", float(record["claim_size"]))):
            with self.subTest(key=key, value=value):
                changed = dict(record)
                changed[key] = value
                with self.assertRaises(CustodyError):
                    decode(_wire(changed))

    def test_wire_case_nonce_cannot_match_marker_when_equal_to_lane_nonce(self):
        record = dict(decode(self.raw), case_nonce=self.fixture.binding.lane_nonce)
        reopened = replace(self.reopened,
                           marker_bytes=self.fixture.binding.lane_nonce.encode("ascii"))
        with self.assertRaises(CustodyError):
            compare(_wire(record), binding=self.fixture.binding, attempt=ATTEMPT,
                    reopened=reopened)

        alternate = next(char * 32 for char in "fedcba9876543210"
                         if char * 32 not in (self.fixture.binding.lane_nonce,
                                              self.receipt.case_nonce))
        self.assertNotEqual(alternate, self.fixture.binding.lane_nonce)
        changed_record = dict(decode(self.raw), case_nonce=alternate)
        with self.assertRaises(CustodyError):
            compare(_wire(changed_record), binding=self.fixture.binding, attempt=ATTEMPT,
                    reopened=self.reopened)

    def test_independent_binding_lane_nonce_must_match_wire(self):
        changed = replace(self.fixture.binding, lane_nonce="a" * 32)
        with self.assertRaises(CustodyError):
            compare(self.raw, binding=changed, attempt=ATTEMPT, reopened=self.reopened)

    def test_encoding_overall_cap_refuses_valid_original_long_session(self):
        with patch("tests.test_d16_held_writer_creation_facts.private_binding",
                   lambda: replace(private_binding(),
                       boot="12345678-1234-4234-8234-123456789abc", session="s" * 4096)):
            fixture, guard, initialized, projector = prepared_projection()
        receipt = projector.project(
            fixture.context, initialized, attempt=ATTEMPT,
            packet_sha256=fixture.binding.packet_sha256,
            lane_nonce=fixture.binding.lane_nonce, boot=fixture.binding.boot)
        with self.assertRaises(CustodyError):
            encode(projector, receipt)

    def test_wire_is_closed_canonical_bounded_and_duplicate_free(self):
        record = dict(decode(self.raw))
        for malformed in (self.raw + b" ", json.dumps(record, sort_keys=True).encode("ascii"),
                          self.raw.replace(b'"schema":', b'"schema":"extra","schema":', 1),
                          b" " + self.raw, b"x" * 4097):
            with self.subTest(prefix=malformed[:24]):
                with self.assertRaises(CustodyError):
                    decode(malformed)

        extra = dict(record, extra="unexpected")
        with self.assertRaises(CustodyError):
            decode(_wire(extra))

        for key, value in (("claim_identity", [True, 3, 503, 0o100600]),
                           ("claim_identity", [2, 3, 503, 0o40700]),
                           ("claim_size", True), ("attempt", "A" * 32)):
            with self.subTest(key=key, value=value):
                changed = dict(record)
                changed[key] = value
                with self.assertRaises(CustodyError):
                    decode(_wire(changed))


if __name__ == "__main__":
    unittest.main()
