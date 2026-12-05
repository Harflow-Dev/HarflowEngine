"""Injected artifact transaction spine; semantic adapters remain mandatory.

This module selects no active bridge. A trusted independently reviewed authority
adapter must validate artifact-specific semantics and linked subordinate files.
The structural transaction alone cannot authorize a lane release.
"""
from dataclasses import dataclass, replace
from contextvars import ContextVar
import re

from .held_writer_committed_io import ArtifactIO
from .held_writer_committed_release import compose_committed_release
from .held_writer_evidence_commitment import (
    EvidenceCommitment, ExpectedCommitment, _check, encode, marker, verify_marker)
from .held_writer_lane_proof import ExpectedProof, TransportObservation
from .held_writer_private_claim_verify import require

_SETTLED = ('lane_proof', 'claim', 'creation', 'guardian_transport',
            'collector_evidence', 'sampler_evidence')
_PRE = ('lane_proof', 'pre_effect_evidence')
_LINKED = ('case_marker', 'case_spec', 'ready', 'final', 'retained')
_AUTHENTICATED_HANDOFF = ContextVar('held_writer_authenticated_handoff', default=None)


def verify_authenticated_handoff(io, context, receipts, linked, observation):
    """Recognize only the current marker-verified original callback arguments.

    This verification supplies no receipt or proof data, and cannot establish a
    handoff. Equal copies and calls outside the synchronous callback refuse.
    """
    active = _AUTHENTICATED_HANDOFF.get()
    require(type(active) is tuple and len(active) == 5
            and all(got is original for got, original in zip(
                (io, context, receipts, linked, observation), active)),
            'actual authenticated adoption handoff')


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


@dataclass(frozen=True)
class Adoption:
    receipts: tuple
    commitment: object
    release: object
    observation: TransportObservation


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


def _adopt(io, context, observation, authenticate_artifacts, clock_domain):
    """Independently reopen fixed files before invoking the semantic authority.

    authenticate_artifacts(context, role_receipts, linked_receipts, observation)
    is a trusted adapter, absent from live selection. It must derive ExpectedProof
    from actual guardian/raw-roster, collector, sampler or installed pre-effect
    authorities; lane-proof and commitment bytes are unavailable to that adapter.
    All linked receipts must be authenticated, never treated as loose hashes.
    """
    require(type(io) is ArtifactIO and type(observation) is TransportObservation,
            'original independent adoption ports')
    roles = _binding(io, context, adopting=True)
    linked = ()
    if context.disposition != 82:
        case = io.read('case_marker')
        require(type(case.raw) is bytes and len(case.raw) == 32
                and re.fullmatch(b'[0-9a-f]{32}', case.raw) is not None,
                'exact reopened case nonce')
        nonce = case.raw.decode('ascii')
        require(nonce != context.lane_nonce and
                context.case_nonce in (None, nonce), 'independent reopened case pin')
        context = replace(context, case_nonce=nonce)
        linked = (case,) + tuple(io.read(role) for role in _LINKED if role != 'case_marker')
    receipts = tuple(io.read(role) for role in roles)
    expected = _expected(context, receipts)
    identities = [(r.reference.device, r.reference.inode) for r in receipts + linked]
    require(len(set(identities)) == len(identities), 'nonaliased linked artifacts')
    committed = io.read('commitment')
    require((committed.reference.device, committed.reference.inode) not in identities,
            'nonaliased commitment')
    verify_marker(observation.stdout, committed.raw, expected)
    authorities = tuple(r for r in receipts if r.role != 'lane_proof')
    require(_AUTHENTICATED_HANDOFF.get() is None, 'nonrecursive authenticated adoption')
    token = _AUTHENTICATED_HANDOFF.set((io, context, authorities, linked, observation))
    try:
        proof = authenticate_artifacts(context, authorities, linked, observation)
    finally:
        _AUTHENTICATED_HANDOFF.reset(token)
    require(type(proof) is ExpectedProof, 'positive independent semantic proof')
    proof_raw = next(r.raw for r in receipts if r.role == 'lane_proof')
    release = compose_committed_release(committed.raw, proof_raw, observation,
                                        expected, proof, clock_domain=clock_domain)
    return Adoption(receipts + linked, committed, release, observation)


def adopt(io, context, observation, *, authenticate_artifacts, clock_domain):
    """Guard the complete adoption, including independent authority and composition.

    On settled entry only, case_nonce may be absent: the single fixed case-marker
    reopen resolves it before any authority callback. The callback receives that
    exact receipt and resolved immutable context, never lane-proof bytes.
    """
    require(type(io) is ArtifactIO, 'exact adoption I/O')
    return io.checked(_adopt, io, context, observation, authenticate_artifacts, clock_domain)
