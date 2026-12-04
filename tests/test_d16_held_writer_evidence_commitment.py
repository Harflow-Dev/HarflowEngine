"""Pure synthetic tests for the held-writer evidence commitment codec."""

import hashlib
import json
import unittest
from dataclasses import replace

from d16_runtime.held_writer_evidence_commitment import (
    MAX_COMMITMENT, SCHEMA, EvidenceCommitment, EvidenceReference,
    ExpectedCommitment, decode, encode, marker, verify_marker,
)
from d16_runtime.policy import CustodyError


BOOT = "12345678-1234-4234-8234-123456789abc"
PACKET = "a" * 64
LANE = "0123456789abcdef0123456789abcdef"
ATTEMPT = "fedcba9876543210fedcba9876543210"
CASE = "11223344556677889900aabbccddeeff"
SETTLED_NAMES = (
    "lane_proof", "claim", "creation", "guardian_transport",
    "collector_evidence", "sampler_evidence",
)
PRE_EFFECT_NAMES = ("lane_proof", "pre_effect_evidence")


def references(names):
    return tuple((name, EvidenceReference(index + 1, index + 101, index + 1001,
                                           format(index + 1, "064x")))
                 for index, name in enumerate(names))


def commitment(disposition=80):
    pre_effect = disposition == 82
    names = PRE_EFFECT_NAMES if pre_effect else SETTLED_NAMES
    return EvidenceCommitment(PACKET, LANE, ATTEMPT, BOOT,
                              None if pre_effect else CASE,
                              disposition, references(names))


def expected(value=None, **changes):
    value = value or commitment()
    base = ExpectedCommitment(value.packet, value.lane_nonce, value.attempt,
                              value.boot, value.case_nonce, value.disposition,
                              value.references)
    return replace(base, **changes)


class EvidenceCommitmentTests(unittest.TestCase):
    def test_round_trip_all_dispositions_and_exact_marker_size(self):
        for status in (80, 81, 82):
            with self.subTest(disposition=status):
                value = commitment(status)
                raw = encode(value)
                independent = expected(value)
                decoded = decode(raw, independent)
                self.assertEqual(decoded, replace(value,
                    references=tuple(sorted(value.references))))
                proof_marker = marker(raw, independent)
                self.assertEqual(len(proof_marker), 112)
                self.assertEqual(proof_marker,
                    f"D16-HELD-LANE {LANE} {hashlib.sha256(raw).hexdigest()}\n".encode())
                self.assertEqual(verify_marker(proof_marker, raw, independent), decoded)

    def test_encoding_is_canonical_compact_sorted_ascii_json(self):
        value = commitment()
        raw = encode(value)
        self.assertLessEqual(len(raw), MAX_COMMITMENT)
        self.assertTrue(raw.isascii())
        self.assertEqual(raw, json.dumps({
            "schema": SCHEMA, "packet": PACKET, "lane_nonce": LANE,
            "attempt": ATTEMPT, "boot": BOOT, "case_nonce": CASE,
            "disposition": 80,
            "references": {name: {
                "device": ref.device, "inode": ref.inode, "size": ref.size,
                "sha256": ref.sha256,
            } for name, ref in value.references},
        }, sort_keys=True, separators=(",", ":"), ensure_ascii=True).encode("ascii"))

    def test_pre_effect_branch_has_null_case_and_only_pre_effect_references(self):
        value = commitment(82)
        raw = encode(value)
        self.assertIsNone(value.case_nonce)
        self.assertEqual(set(json.loads(raw)["references"]), set(PRE_EFFECT_NAMES))
        self.assertEqual(decode(raw, expected(value)), value)

        wrong_refs = references(("lane_proof", "claim"))
        with self.assertRaises(CustodyError):
            encode(replace(value, references=wrong_refs))
        with self.assertRaises(CustodyError):
            encode(replace(value, case_nonce=CASE))

    def test_settled_branches_require_the_exact_settled_references_and_case(self):
        for status in (80, 81):
            value = commitment(status)
            with self.subTest(disposition=status):
                for bad in (
                    replace(value, case_nonce=None),
                    replace(value, case_nonce=LANE),
                    replace(value, references=value.references[:-1]),
                    replace(value, references=value.references + (("other", value.references[0][1]),)),
                    replace(value, references=references(PRE_EFFECT_NAMES)),
                ):
                    with self.assertRaises(CustodyError):
                        encode(bad)

    def test_expected_context_and_each_reference_are_independent(self):
        value = commitment()
        raw = encode(value)
        changes = (
            {"packet": "b" * 64}, {"lane_nonce": "1" * 32},
            {"attempt": "2" * 32}, {"boot": "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"},
            {"case_nonce": "3" * 32}, {"disposition": 81},
        )
        for change in changes:
            with self.subTest(change=change), self.assertRaises(CustodyError):
                decode(raw, expected(value, **change))

        for index, (name, ref) in enumerate(value.references):
            for drift in (replace(ref, size=ref.size + 1),
                          replace(ref, sha256="f" * 64)):
                refs = list(value.references)
                refs[index] = (name, drift)
                with self.subTest(name=name, ref=drift), self.assertRaises(CustodyError):
                    decode(raw, expected(value, references=tuple(refs)))

    def test_duplicate_keys_and_noncanonical_json_are_rejected(self):
        raw = encode(commitment())
        duplicate = raw[:-1] + b',"packet":"' + PACKET.encode() + b'"}'
        for invalid in (duplicate, b" " + raw, raw.replace(b":", b": ", 1)):
            with self.subTest(invalid=invalid[:30]), self.assertRaises(CustodyError):
                decode(invalid, expected())

    def test_alias_ids_malformed_scalars_and_unbounded_commitments_refuse(self):
        value = commitment()
        refs = list(value.references)
        refs[1] = (refs[1][0], replace(refs[1][1], device=refs[0][1].device,
                                      inode=refs[0][1].inode))
        with self.assertRaises(CustodyError):
            encode(replace(value, references=tuple(refs)))

        invalid = (
            replace(value, packet="A" * 64), replace(value, boot=BOOT.upper()),
            replace(value, disposition=True),
            replace(value, references=(("lane_proof", replace(value.references[0][1], size=True)),
                *value.references[1:])),
            replace(value, references=(("lane_proof", replace(value.references[0][1],
                device=2**63)), *value.references[1:])),
        )
        for bad in invalid:
            with self.subTest(bad=bad), self.assertRaises(CustodyError):
                encode(bad)
        with self.assertRaises(CustodyError):
            decode(b"x" * (MAX_COMMITMENT + 1), expected())

    def test_marker_requires_complete_exact_bytes_and_rejects_legacy_payload(self):
        raw = encode(commitment())
        independent = expected()
        valid = marker(raw, independent)
        for bad in (valid[:-1], valid + b"\n", b"D16-HELD-LANE " + b"0" * 109 + b"\n",
                    b"D16-HELD-LANE " + LANE.encode() + b" " + b"0" * 64 + b"\n"):
            with self.subTest(bad=bad), self.assertRaises(CustodyError):
                verify_marker(bad, raw, independent)
        for non_commitment in (b"legacy lane payload", b"", raw + b"\n"):
            with self.subTest(non_commitment=non_commitment), self.assertRaises(CustodyError):
                verify_marker(valid, non_commitment, independent)
        with self.assertRaises(CustodyError):
            marker(raw, expected(commitment(), lane_nonce="9" * 32))


if __name__ == "__main__":
    unittest.main()
