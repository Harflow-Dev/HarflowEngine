"""Pure synthetic tests for committed held-writer release composition."""

import hashlib
import unittest
from dataclasses import replace
from unittest.mock import patch

from d16_runtime.held_writer_evidence_commitment import (
    EvidenceCommitment, EvidenceReference, ExpectedCommitment, decode, encode,
    marker,
)
from d16_runtime.held_writer_lane import Disposition, OriginalWait
from d16_runtime.held_writer_lane_proof import MAX_PAYLOAD, compose_release
from d16_runtime.held_writer_committed_release import compose_committed_release
from d16_runtime.policy import CustodyError
from test_d16_held_writer_lane_proof import Fixture as ProofFixture


ATTEMPT = "fedcba9876543210fedcba9876543210"
CLOCK = "registered-monotonic-ns"


def committed_fixture(disposition=Disposition.SETTLED_HEALTHY, *, proof_raw=None):
    proof = ProofFixture(disposition, pre_effect_settled=(
        disposition is Disposition.PRE_EFFECT_REFUSAL))
    proof_raw = proof.raw if proof_raw is None else proof_raw
    case_nonce = None if disposition is Disposition.PRE_EFFECT_REFUSAL else proof.expected.expected_case_nonce
    names = ("lane_proof", "pre_effect_evidence") if case_nonce is None else (
        "lane_proof", "claim", "creation", "guardian_transport",
        "collector_evidence", "sampler_evidence")
    references = tuple((name, EvidenceReference(index + 1, index + 101,
        len(proof_raw) if name == "lane_proof" else index + 1001,
        hashlib.sha256(proof_raw).hexdigest() if name == "lane_proof"
        else format(index + 1, "064x"))) for index, name in enumerate(names))
    value = EvidenceCommitment("a" * 64, proof.binding.nonce, ATTEMPT,
        proof.child.boot, case_nonce, disposition.value, references)
    expected = ExpectedCommitment(value.packet, value.lane_nonce, value.attempt,
        value.boot, value.case_nonce, value.disposition, value.references)
    raw = encode(value)
    observation = proof.transport(clock_domain=CLOCK)
    observation = replace(observation, stdout=marker(raw, expected))
    return proof, proof_raw, raw, expected, observation


class CommittedReleaseTests(unittest.TestCase):
    def compose(self, fixture):
        proof, proof_raw, commitment_raw, expected, observation = fixture
        return compose_committed_release(commitment_raw, proof_raw, observation,
            expected, proof.expected, clock_domain=CLOCK)

    def test_positive_normal_dispositions_keep_payload_digest_and_separate_commitment_digest(self):
        for disposition in (Disposition.SETTLED_HEALTHY,
                            Disposition.SETTLED_FAILED,
                            Disposition.PRE_EFFECT_REFUSAL):
            with self.subTest(disposition=disposition):
                fixture = committed_fixture(disposition)
                result = self.compose(fixture)
                self.assertEqual(result.release_proof.digest,
                                 hashlib.sha256(fixture[1]).hexdigest())
                self.assertEqual(result.commitment_digest,
                                 hashlib.sha256(fixture[2]).hexdigest())
                self.assertEqual(result.release_proof.disposition, disposition)
                self.assertEqual(result.release_proof.original_waits[-1],
                                 fixture[4].child_wait)

    def test_rejects_wrong_original_wait_eof_clock_and_frame(self):
        fixture = committed_fixture()
        proof, proof_raw, commitment_raw, expected, observation = fixture
        bad_observations = (
            replace(observation, child_wait=OriginalWait(proof.child, 81 << 8)),
            replace(observation, child_wait=OriginalWait(proof.child, (80 << 8) | 2)),
            replace(observation, child_wait=OriginalWait(
                replace(proof.child, pid=proof.child.pid + 10), 80 << 8)),
            replace(observation, stdout_eof_ns=observation.reap_ns),
            replace(observation, stderr_eof_ns=0),
            replace(observation, clock_domain="other-clock"),
            replace(observation, stderr=b"unexpected"),
            replace(observation, stdout=observation.stdout + b"extra"),
        )
        for bad in bad_observations:
            with self.subTest(observation=bad), self.assertRaises(CustodyError):
                compose_committed_release(commitment_raw, proof_raw, bad,
                    expected, proof.expected, clock_domain=CLOCK)

    def test_rejects_independent_commitment_context_and_proof_link_drift(self):
        fixture = committed_fixture()
        proof, proof_raw, commitment_raw, expected, observation = fixture
        mismatches = (
            replace(expected, packet="b" * 64),
            replace(expected, lane_nonce="1" * 32),
            replace(expected, attempt="2" * 32),
            replace(expected, boot="aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"),
            replace(expected, case_nonce="3" * 32),
            replace(expected, disposition=81),
        )
        for wrong in mismatches:
            with self.subTest(expected=wrong), self.assertRaises(CustodyError):
                compose_committed_release(commitment_raw, proof_raw, observation,
                    wrong, proof.expected, clock_domain=CLOCK)

        refs = list(expected.references)
        name, ref = refs[0]
        refs[0] = (name, replace(ref, size=ref.size + 1))
        with self.assertRaises(CustodyError):
            compose_committed_release(commitment_raw, proof_raw, observation,
                replace(expected, references=tuple(refs)), proof.expected,
                clock_domain=CLOCK)

        wrong_proof = replace(proof.expected,
            expected_case_nonce="3" * 32)
        with self.assertRaises(CustodyError):
            compose_committed_release(commitment_raw, proof_raw, observation,
                expected, wrong_proof, clock_domain=CLOCK)

    def test_rejects_valid_marker_whose_independent_commitment_disagrees_with_proof(self):
        proof, proof_raw, commitment_raw, expected, observation = committed_fixture()
        original = decode(commitment_raw, expected)
        for change in (
            {"packet": "b" * 64}, {"lane_nonce": "1" * 32},
            {"boot": "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"},
            {"case_nonce": "2" * 32}, {"disposition": 81},
        ):
            with self.subTest(change=change):
                changed_value = replace(original, **change)
                changed_expected = replace(expected, **change)
                changed_raw = encode(changed_value)
                changed_observation = replace(observation,
                    stdout=marker(changed_raw, changed_expected))
                with self.assertRaises(CustodyError):
                    compose_committed_release(changed_raw, proof_raw,
                        changed_observation, changed_expected, proof.expected,
                        clock_domain=CLOCK)

    def test_committed_and_legacy_marker_modes_do_not_substitute_for_each_other(self):
        proof, proof_raw, commitment_raw, expected, observation = committed_fixture()
        legacy_marker = (f"D16-HELD-LANE {proof.binding.nonce} "
                         f"{hashlib.sha256(proof_raw).hexdigest()}\n").encode()
        self.assertEqual(len(legacy_marker), 112)
        with self.assertRaises(CustodyError):
            compose_committed_release(commitment_raw, proof_raw,
                replace(observation, stdout=legacy_marker), expected,
                proof.expected, clock_domain=CLOCK)
        with self.assertRaises(CustodyError):
            compose_release(proof_raw, observation, proof.expected,
                clock_domain=CLOCK)

    def test_rejects_same_size_reference_digest_and_independent_file_identity_drift(self):
        proof, proof_raw, commitment_raw, expected, observation = committed_fixture()
        refs = list(expected.references)
        lane_index = next(i for i, entry in enumerate(refs) if entry[0] == "lane_proof")
        name, reference = refs[lane_index]

        refs[lane_index] = (name, replace(reference, sha256="f" * 64))
        changed_digest_expected = replace(expected, references=tuple(refs))
        changed_digest_raw = encode(replace(decode(commitment_raw, expected),
            references=tuple(refs)))
        changed_digest_observation = replace(observation,
            stdout=marker(changed_digest_raw, changed_digest_expected))
        self.assertEqual(reference.size, len(proof_raw))
        with self.assertRaises(CustodyError):
            compose_committed_release(changed_digest_raw, proof_raw,
                changed_digest_observation, changed_digest_expected,
                proof.expected, clock_domain=CLOCK)

        for field, changed in (("device", reference.device + 1000),
                               ("inode", reference.inode + 1000)):
            with self.subTest(identity_field=field):
                refs = list(expected.references)
                refs[lane_index] = (name, replace(reference, **{field: changed}))
                independently_changed = replace(expected, references=tuple(refs))
                self.assertEqual(reference.sha256, refs[lane_index][1].sha256)
                with self.assertRaises(CustodyError):
                    compose_committed_release(commitment_raw, proof_raw,
                        observation, independently_changed, proof.expected,
                        clock_domain=CLOCK)

    def test_rejects_altered_proof_bytes_and_oversize_even_with_matching_reference(self):
        proof, proof_raw, commitment_raw, expected, observation = committed_fixture()
        altered_proof = proof_raw[:-1] + bytes((proof_raw[-1] ^ 1,))
        with self.assertRaises(CustodyError):
            compose_committed_release(commitment_raw, altered_proof, observation,
                expected, proof.expected, clock_domain=CLOCK)

        oversized = b"x" * (MAX_PAYLOAD + 1)
        oversized_fixture = committed_fixture(proof_raw=oversized)
        self.assertEqual(oversized_fixture[3].references[0][1].size, len(oversized))
        original_sha256 = hashlib.sha256
        with patch("d16_runtime.held_writer_committed_release.hashlib.sha256",
                   wraps=original_sha256) as sha256:
            with self.assertRaises(CustodyError):
                self.compose(oversized_fixture)
            self.assertFalse(any(call.args == (oversized,)
                                 for call in sha256.call_args_list))


if __name__ == "__main__":
    unittest.main()
