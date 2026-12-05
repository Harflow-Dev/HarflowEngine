"""Artifact publication without independent adoption or release composition."""
from dataclasses import dataclass
import re

from .held_writer_committed_io import ArtifactIO
from .held_writer_evidence_commitment import (
    EvidenceCommitment, ExpectedCommitment, _check, encode, marker)
from .held_writer_private_claim_verify import require

_SETTLED = ('lane_proof', 'claim', 'creation', 'guardian_transport',
            'collector_evidence', 'sampler_evidence')
_PRE = ('lane_proof', 'pre_effect_evidence')


@dataclass(frozen=True)
class Context:
    packet: str
    lane_nonce: str
    attempt: str
    boot: str
    case_nonce: str | None
    disposition: int


@dataclass(frozen=True)
class Publication:
    receipts: tuple
    commitment: object
    marker: bytes


def _expected(context, receipts):
    require(type(context) is Context, 'independent transaction context')
    result = ExpectedCommitment(context.packet, context.lane_nonce, context.attempt,
                               context.boot, context.case_nonce, context.disposition,
                               tuple(sorted((r.role, r.reference) for r in receipts)))
    _check(result, expected=True)
    return result


def _roles(context):
    require(type(context) is Context and type(context.disposition) is int
            and context.disposition in (80, 81, 82), 'closed disposition')
    return _PRE if context.disposition == 82 else _SETTLED


def _binding(io, context, *, adopting=False):
    roles = _roles(context)
    b = io.binding
    require(context.packet == b.packet_sha256 and context.lane_nonce == b.lane_nonce
            and context.boot == b.boot, 'original private transaction binding')
    require(type(context.attempt) is str and re.fullmatch('[0-9a-f]{32}', context.attempt),
            'independent attempt pin')
    if context.disposition == 82:
        require(set(io.namespaces) == {'parent'}, 'pre-effect parent namespace only')
    valid_case = context.case_nonce is None
    if context.disposition != 82:
        valid_case = ((adopting and context.case_nonce is None) or
                      type(context.case_nonce) is str and
                      re.fullmatch('[0-9a-f]{32}', context.case_nonce) is not None and
                      context.case_nonce != context.lane_nonce)
    require(valid_case, 'independent case pin')
    return roles


def publish(io, context, artifacts, *, emit_marker):
    """Publish new bytes, reopen originals, commit last, emit marker last.

    Existing claim and transport must retain their original publication owner.
    No result is returned if marker emission, close or any earlier step fails.
    emit_marker is an injected exact-write adapter returning the byte count.
    """
    require(type(io) is ArtifactIO and type(artifacts) is dict, 'exact publication ports')
    roles = _binding(io, context)
    expected_new = {r for r in roles if not io.specs[r].existing}
    require(set(artifacts) == expected_new, 'exact new artifact roles')
    originals = {role: io.read(role) for role in roles if io.specs[role].existing}
    receipts = []
    for role in roles:
        receipts.append(originals[role] if role in originals else
                        io.publish(role, artifacts[role]))
    expected = _expected(context, receipts)
    value = EvidenceCommitment(expected.packet, expected.lane_nonce, expected.attempt,
                               expected.boot, expected.case_nonce, expected.disposition,
                               expected.references)
    committed = io.publish('commitment', encode(value))
    raw_marker = marker(committed.raw, expected)
    written = io.emit_marker(emit_marker, raw_marker)
    require(type(written) is int and written == len(raw_marker),
            'exact original stdout marker write')
    return Publication(tuple(receipts), committed, raw_marker)
