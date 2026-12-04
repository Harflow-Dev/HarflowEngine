"""Pure transferable creation facts; parsing alone grants no authenticity.

Independent Binding and Reopened inputs must originate outside the decoded record.
A future adopter must first authenticate the original settled inner transport and
commitment. This module neither reads files nor selects release or cleanup.
"""
from dataclasses import dataclass
import hashlib
import json
import re

from .held_writer_creation_facts import Projector, Receipt
from .held_writer_private_claim import Binding, _binding
from .held_writer_private_claim_verify import require


@dataclass(frozen=True)
class Reopened:
    parent_identity: tuple
    claim_identity: tuple
    case_identity: tuple
    recorder_identity: tuple
    claim_bytes: bytes
    spec_bytes: bytes
    marker_bytes: bytes


@dataclass(frozen=True)
class Comparison:
    creation_sha256: str


_KEYS = {'schema', 'packet_sha256', 'attempt', 'lane_nonce', 'boot', 'session',
         'case_nonce', 'claim_name', 'case_name', 'recorder_name',
         'parent_identity', 'claim_identity', 'case_identity', 'recorder_identity',
         'claim_size', 'claim_sha256', 'spec_size', 'spec_sha256'}


def _hex(value, length):
    return type(value) is str and re.fullmatch('[0-9a-f]{%d}' % length, value) is not None


def _identity(value, mode, *, wire=False):
    require(type(value) is (list if wire else tuple) and len(value) == 4
            and all(type(n) is int for n in value)
            and all(0 < n < 2 ** 63 for n in value[:2])
            and value[2:] == ([503, mode] if wire else (503, mode)),
            'exact transferable private identity')
    return tuple(value)


def _binding_checked(binding):
    require(type(binding) is Binding, 'independent exact Binding')
    _binding(binding)
    _identity(binding.parent_identity, 0o40700)
    require(re.fullmatch('[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}', binding.boot)
            is not None, 'canonical binding boot')


def _claim(binding):
    b = binding
    return (json.dumps(dict(packet_sha256=b.packet_sha256, lane_nonce=b.lane_nonce,
        session=b.session, boot=b.boot, claim=b.claim_name, case=b.case_name,
        recorder=b.recorder_name), sort_keys=True) + '\n').encode()


def _spec(binding, nonce):
    b = binding
    return (json.dumps(dict(mode='output-control', nonce=nonce, ctl=b.ctl,
        ctl_sha256=b.ctl_sha256, observer=b.observer, observer_sha256=b.observer_sha256,
        subject_source_commit=b.subject_commit,
        fake_sha256=dict((n, digest) for n, _, digest in b.sources)['fake_agent.py'],
        custody_source_sha256={n: digest for n, _, digest in b.sources}),
        sort_keys=True) + '\n').encode()


def _digest(data):
    return hashlib.sha256(data).hexdigest()


def _canonical(record):
    return json.dumps(record, sort_keys=True, separators=(',', ':'), ensure_ascii=True).encode('ascii')


def _validate(record):
    require(type(record) is dict and set(record) == _KEYS
            and record['schema'] == 'd16-held-creation-v1', 'closed creation record')
    for key, length in (('packet_sha256', 64), ('attempt', 32), ('lane_nonce', 32),
                        ('case_nonce', 32), ('claim_sha256', 64), ('spec_sha256', 64)):
        require(_hex(record[key], length), 'canonical creation ' + key)
    require(type(record['boot']) is str and re.fullmatch(
        '[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}', record['boot']) is not None,
        'canonical creation boot')
    require(type(record['session']) is str and 0 < len(record['session']) <= 4096,
            'exact creation session')
    names = [record[n + '_name'] for n in ('claim', 'case', 'recorder')]
    require(all(type(n) is str and re.fullmatch('[A-Za-z0-9][A-Za-z0-9_.-]{0,119}', n)
                for n in names) and len(set(names)) == 3, 'distinct canonical names')
    pins = [_identity(record[n + '_identity'], 0o100600 if n == 'claim' else 0o40700,
                      wire=True) for n in ('parent', 'claim', 'case', 'recorder')]
    require(len({p[:2] for p in pins}) == 4, 'distinct private identities')
    require(record['case_nonce'] != record['lane_nonce'], 'distinct case nonce')
    for name, cap in (('claim', 8192), ('spec', 16384)):
        size = record[name + '_size']
        require(type(size) is int and 0 < size <= cap, 'bounded exact ' + name)
    return record


def _pairs(items):
    result = {}
    for key, value in items:
        require(key not in result, 'duplicate creation key')
        result[key] = value
    return result


def decode(raw):
    """Validate structure and canonical encoding only, never acceptance."""
    require(type(raw) is bytes and 0 < len(raw) <= 4096, 'bounded creation bytes')
    try:
        record = json.loads(raw.decode('ascii'), object_pairs_hook=_pairs)
    except (ValueError, UnicodeError, RecursionError) as exc:
        require(False, 'invalid creation JSON: ' + type(exc).__name__)
    _validate(record)
    require(_canonical(record) == raw, 'canonical exact creation bytes')
    return record


def encode(projector, receipt):
    """Encode only the retained exact successful original local projection."""
    require(type(projector) is Projector and type(receipt) is Receipt
            and projector.used is True and projector.refusal is None
            and projector.receipt is receipt, 'exact successful original projector receipt')
    require(receipt.context is projector.context and receipt.binding is projector.context.binding,
            'original receipt context and binding')
    b = receipt.binding
    _binding_checked(b)
    require(receipt == projector._build(receipt.initialized), 'unchanged retained creation facts')
    require(_hex(receipt.case_nonce, 32) and receipt.case_nonce == receipt.prepared.nonce,
            'retained exact case nonce')
    claim, spec = _claim(b), _spec(b, receipt.case_nonce)
    require(type(receipt.claim_bytes) is bytes and receipt.claim_bytes == claim
            and receipt.claim_sha256 == _digest(claim)
            and type(receipt.spec_bytes) is bytes and receipt.spec_bytes == spec
            and receipt.spec_sha256 == _digest(spec), 'retained original exact bytes and digests')
    record = dict(schema='d16-held-creation-v1', packet_sha256=b.packet_sha256,
        attempt=receipt.attempt, lane_nonce=b.lane_nonce, boot=b.boot, session=b.session,
        case_nonce=receipt.case_nonce, claim_name=b.claim_name, case_name=b.case_name,
        recorder_name=b.recorder_name, claim_size=len(claim), claim_sha256=_digest(claim),
        spec_size=len(spec), spec_sha256=_digest(spec))
    for name in ('parent', 'claim', 'case', 'recorder'):
        record[name + '_identity'] = list(getattr(receipt, name + '_identity'))
    raw = _canonical(_validate(record))
    require(len(raw) <= 4096, 'bounded creation encoding')
    return raw


def compare(raw, *, binding, attempt, reopened):
    """Compare independently reopened evidence; no wire-derived input is allowed."""
    record = decode(raw)
    _binding_checked(binding)
    require(_hex(attempt, 32) and type(reopened) is Reopened,
            'independent attempt and reopened evidence')
    b, r = binding, reopened
    expected = dict(packet_sha256=b.packet_sha256, attempt=attempt, lane_nonce=b.lane_nonce,
        boot=b.boot, session=b.session, claim_name=b.claim_name, case_name=b.case_name,
        recorder_name=b.recorder_name)
    require(all(record[k] == v for k, v in expected.items()), 'independent creation binding')
    for name in ('parent', 'claim', 'case', 'recorder'):
        pin = _identity(getattr(r, name + '_identity'), 0o100600 if name == 'claim' else 0o40700)
        require(tuple(record[name + '_identity']) == pin, 'reopened exact ' + name)
    require(r.parent_identity == b.parent_identity, 'independent exact parent pin')
    require(type(r.marker_bytes) is bytes
            and re.fullmatch(b'[0-9a-f]{32}', r.marker_bytes) is not None,
            'exact reopened case marker')
    nonce = r.marker_bytes.decode('ascii')
    require(nonce == record['case_nonce'] and nonce != b.lane_nonce, 'independent case nonce')
    for name, expected_bytes, cap in (('claim', _claim(b), 8192), ('spec', _spec(b, nonce), 16384)):
        observed = getattr(r, name + '_bytes')
        require(type(observed) is bytes and observed == expected_bytes
                and 0 < len(observed) <= cap and record[name + '_size'] == len(observed)
                and record[name + '_sha256'] == _digest(observed), 'independent exact ' + name)
    return Comparison(_digest(raw))
