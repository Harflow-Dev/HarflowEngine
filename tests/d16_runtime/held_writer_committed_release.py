"""Pure committed release composition; callers supply independent authority.

The adopter retains the original wait object and independent attempt pin. This
module checks their values, but cannot establish ownership or file observations.
"""
from dataclasses import dataclass
import hashlib

from .held_writer_evidence_commitment import (
    ExpectedCommitment, _check as _check_commitment, verify_marker)
from .held_writer_lane import ReleaseProof
from .held_writer_lane_proof import (
    MAX_PAYLOAD, ExpectedProof, TransportObservation, _expected, _require, _transport,
    _release, decode_payload)


@dataclass(frozen=True)
class CommittedRelease:
    release_proof: ReleaseProof
    commitment_digest: str


def compose_committed_release(commitment_raw: bytes, proof_raw: bytes,
                              observation: TransportObservation,
                              expected_commitment: ExpectedCommitment,
                              expected_proof: ExpectedProof, *,
                              clock_domain: str) -> CommittedRelease:
    """Verify the captured commitment marker without substituting stdout bytes."""
    _expected(expected_proof)
    _check_commitment(expected_commitment, expected=True)
    payload = expected_proof.payload
    wait = _transport(observation, payload, clock_domain)
    _require(type(observation.stderr) is bytes and observation.stderr == b'', 'frame')
    commitment = verify_marker(observation.stdout, commitment_raw, expected_commitment)
    _require(commitment.packet == payload.binding.packet
             and commitment.lane_nonce == payload.binding.nonce
             and commitment.boot == payload.child.boot
             and commitment.disposition == payload.disposition.value
             and commitment.case_nonce == expected_proof.expected_case_nonce,
             'commitment_binding')
    reference = dict(commitment.references)['lane_proof']
    _require(type(proof_raw) is bytes and 0 < len(proof_raw) <= MAX_PAYLOAD, 'size')
    digest = hashlib.sha256(proof_raw).hexdigest()
    _require(reference.size == len(proof_raw) and reference.sha256 == digest,
             'commitment_proof_reference')
    decoded = decode_payload(proof_raw, expected_proof)
    return CommittedRelease(_release(decoded, expected_proof, wait, digest),
                            hashlib.sha256(commitment_raw).hexdigest())
