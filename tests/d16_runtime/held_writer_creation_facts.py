"""Pure local projection of retained original private creation observations.

These facts carry no cross-process authority or continuous namespace proof.
No descriptor is queried, closed, or transferred by this module.
"""
from dataclasses import dataclass
import hashlib
import json
import re

from .held_writer_owner_handoff import Context, Handoff, ClaimResult, Initialized, Classification
from .held_writer_private_claim import Binding, Prepared, PrivateClaim, _binding
from .held_writer_private_claim_verify import require


@dataclass(frozen=True)
class Receipt:
    context: Context
    binding: Binding
    claim: ClaimResult
    initialized: Initialized
    prepared: Prepared
    attempt: str
    packet_sha256: str
    lane_nonce: str
    boot: str
    case_nonce: str
    names: tuple
    descriptors: tuple
    parent_identity: tuple
    claim_identity: tuple
    case_identity: tuple
    recorder_identity: tuple
    claim_bytes: bytes
    claim_sha256: str
    spec_bytes: bytes
    spec_sha256: str
    claim_observations: tuple


def _hex(value, length):
    return type(value) is str and re.fullmatch('[0-9a-f]{%d}' % length, value) is not None


def _identity(value, mode):
    require(type(value) is tuple and len(value) == 4
            and all(type(n) is int for n in value)
            and value[0] >= 0 and value[1] > 0 and value[2:] == (503, mode),
            'exact retained private identity')
    return value


def _observations(private, parent, name, *, stable_history=True):
    require(type(private.observed_named) is list, 'retained named history')
    result = []
    for row in private.observed_named:
        require(type(row) is dict and set(row) == {'parent', 'name', 'expected', 'observed'}
                and type(row['parent']) is int and type(row['name']) is str,
                'typed original named comparison')
        if row['parent'] == parent and row['name'] == name:
            expected, observed = row['expected'], row['observed']
            require(type(expected) is tuple and len(expected) == 8
                    and all(type(n) is int for n in expected)
                    and type(observed) is tuple and len(observed) == 8
                    and all(type(n) is int for n in observed)
                    and expected == observed, 'matching raw named comparison')
            result.append((parent, name, expected, observed))
    require(result and (not stable_history
            or all(r[2] == result[0][2] for r in result)),
            'stable retained original named history')
    return tuple(result)


class Projector:
    """One attempted projection; callers retain every original and descriptor."""
    def __init__(self, context, private_claim, guard, *, attempt, packet_sha256,
                 lane_nonce, boot):
        require(type(context) is Context and type(context.binding) is Binding,
                'exact local context binding')
        _binding(context.binding)
        require(type(private_claim) is PrivateClaim and private_claim.context is context
                and private_claim.binding is context.binding
                and type(guard) is Handoff and guard.context is context,
                'exact local preparation and handoff')
        self.context, self.private, self.guard = context, private_claim, guard
        self.attempt, self.packet_sha256 = attempt, packet_sha256
        self.lane_nonce, self.boot = lane_nonce, boot
        self.used = False
        self.receipt = self.refusal = None
        self._pins(attempt, packet_sha256, lane_nonce, boot)

    def _pins(self, attempt, packet, lane, boot):
        b = self.context.binding
        require(_hex(attempt, 32) and attempt == self.attempt
                and type(packet) is str and packet == self.packet_sha256 == b.packet_sha256
                and type(lane) is str and lane == self.lane_nonce == b.lane_nonce
                and type(boot) is str and boot == self.boot == b.boot
                and re.fullmatch('[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}', boot),
                'independent canonical attempt packet lane and boot')

    def _originals(self, initialized):
        p, g, c = self.private, self.guard, self.context
        require(type(c) is Context and type(c.binding) is Binding
                and p.context is c and p.binding is c.binding
                and g.context is c and g.used is True,
                'unchanged original preparation and handoff context')
        _binding(c.binding)
        claim = g.claimed
        require(g.interruption is None and g.validated_context is True
                and type(claim) is ClaimResult and claim is p.claim_result
                and claim.context is c and claim.classification is Classification.ACCEPTED
                and type(initialized) is Initialized and initialized is g.initialized
                and initialized.context is c and initialized.claim is claim
                and initialized.classification is Classification.ACCEPTED
                and type(initialized.binding) is Prepared,
                'accepted exact original claim and initialization')
        require(p.called is True and p.initiated is True and p.consumed is True
                and p.initializer_used is True and p.claim_state == 'verified-consumed',
                'positive retained claim custody')
        fds = (p.parent, p.claim_fd, p.root, p.recorder)
        require(all(type(fd) is int and fd >= 0 for fd in fds)
                and len(set(fds)) == 4 and type(p.handles) is list
                and all(type(fd) is int and fd >= 0 for fd in p.handles)
                and all(p.handles.count(fd) == 1 for fd in fds)
                and type(claim.original) is int and claim.original == p.claim_fd,
                'distinct retained original descriptor roles')
        return claim, initialized.binding, fds

    def _build(self, initialized):
        b, p = self.context.binding, self.private
        claim, prepared, fds = self._originals(initialized)
        parent = _identity(b.parent_identity, 0o40700)
        require(type(p.observed) is list and p.observed
                and all(type(pin) is tuple and pin == parent
                        and all(type(n) is int for n in pin) for pin in p.observed),
                'retained verified original parent history')
        case = _identity(prepared.case_identity, 0o40700)
        recorder = _identity(prepared.recorder_identity, 0o40700)
        require(len({v[:2] for v in (parent, case, recorder)}) == 3,
                'separate parent case and recorder')
        require(type(prepared.case_path) is str and prepared.case_path == b.parent_path + '/' + b.case_name
                and type(prepared.recorder_path) is str
                and prepared.recorder_path == b.parent_path + '/' + b.recorder_name
                and _hex(prepared.nonce, 32) and prepared.nonce != b.lane_nonce,
                'exact prepared paths and separate case nonce')
        for name, pin in ((b.case_name, case), (b.recorder_name, recorder)):
            rows = _observations(p, p.parent, name, stable_history=False)
            require(all(row[2][:4] == pin for row in rows),
                    'retained prepared original identity')
        receipt = (json.dumps(dict(packet_sha256=b.packet_sha256, lane_nonce=b.lane_nonce,
            session=b.session, boot=b.boot, claim=b.claim_name, case=b.case_name,
            recorder=b.recorder_name), sort_keys=True) + '\n').encode()
        require(type(claim.receipt) is bytes and claim.receipt == receipt
                and 0 < len(receipt) <= 8192, 'exact retained original claim bytes')
        rows = _observations(p, p.parent, b.claim_name)
        raw = rows[0][2]
        claim_pin = _identity(raw[:4], 0o100600)
        require(raw[4] == 1 and raw[5] == len(receipt)
                and claim_pin[:2] not in {v[:2] for v in (parent, case, recorder)},
                'exact one-link original claim metadata')
        spec = dict(mode='output-control', nonce=prepared.nonce, ctl=b.ctl,
            ctl_sha256=b.ctl_sha256, observer=b.observer, observer_sha256=b.observer_sha256,
            subject_source_commit=b.subject_commit,
            fake_sha256=hashlib.sha256(dict((n, data) for n, data, _ in b.sources)['fake_agent.py']).hexdigest(),
            custody_source_sha256={n: digest for n, _, digest in b.sources})
        encoded = (json.dumps(spec, sort_keys=True) + '\n').encode()
        require(type(prepared.spec_bytes) is bytes and prepared.spec_bytes == encoded
                and len(encoded) <= 16384, 'exact retained original spec bytes')
        return Receipt(self.context, b, claim, initialized, prepared, self.attempt,
            b.packet_sha256, b.lane_nonce, b.boot, prepared.nonce,
            (b.claim_name, b.case_name, b.recorder_name), fds, parent, claim_pin,
            case, recorder, receipt, hashlib.sha256(receipt).hexdigest(), encoded,
            hashlib.sha256(encoded).hexdigest(), rows)

    def project(self, context, initialized, *, attempt, packet_sha256, lane_nonce, boot):
        require(not self.used, 'creation projection already consumed')
        self.used = True
        try:
            require(context is self.context, 'original projection context')
            self._pins(attempt, packet_sha256, lane_nonce, boot)
            self.receipt = self._build(initialized)
            return self.receipt
        except BaseException as exc:
            self.refusal = exc
            raise
