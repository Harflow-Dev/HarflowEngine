"""Pure evidence commitments; decoded references confer no observation authority.

ExpectedCommitment must be reconstructed from independent verified reads and
pins, never copied from the commitment. This codec neither authenticates files
nor establishes original ownership or disposition. Encoding checks structure only.
"""
from dataclasses import dataclass
import hashlib
import json
import re

from .policy import CustodyError

SCHEMA = 'd16-held-evidence-commitment-v1'
MAX_PAYLOAD = 131072
MAX_COMMITMENT = 4096
MARKER_SIZE = 112
_SETTLED = frozenset(('lane_proof', 'claim', 'creation', 'guardian_transport',
                      'collector_evidence', 'sampler_evidence'))
_PRE_EFFECT = frozenset(('lane_proof', 'pre_effect_evidence'))
_KEYS = frozenset(('schema', 'packet', 'lane_nonce', 'attempt', 'boot',
                   'case_nonce', 'disposition', 'references'))
_REF_KEYS = frozenset(('device', 'inode', 'size', 'sha256'))


@dataclass(frozen=True)
class EvidenceReference:
    device: int
    inode: int
    size: int
    sha256: str


@dataclass(frozen=True)
class EvidenceCommitment:
    packet: str
    lane_nonce: str
    attempt: str
    boot: str
    case_nonce: str | None
    disposition: int
    references: tuple[tuple[str, EvidenceReference], ...]


@dataclass(frozen=True)
class ExpectedCommitment:
    """Independent context and exact original references, never decoded authority."""
    packet: str
    lane_nonce: str
    attempt: str
    boot: str
    case_nonce: str | None
    disposition: int
    references: tuple[tuple[str, EvidenceReference], ...]


def _require(condition, reason):
    if not condition:
        raise CustodyError('evidence_commitment_' + reason)


def _hex(value, length):
    return (type(value) is str and
            re.fullmatch('[0-9a-f]{' + str(length) + '}', value) is not None)


def _check(value, expected=False):
    _require(type(value) is (ExpectedCommitment if expected else EvidenceCommitment),
             'type')
    _require(_hex(value.packet, 64) and _hex(value.lane_nonce, 32)
             and _hex(value.attempt, 32), 'binding')
    _require(type(value.boot) is str and re.fullmatch(
        '[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}',
        value.boot) is not None, 'boot')
    _require(type(value.disposition) is int and value.disposition in (80, 81, 82),
             'disposition')
    pre = value.disposition == 82
    _require(value.case_nonce is None if pre else
             _hex(value.case_nonce, 32) and value.case_nonce != value.lane_nonce,
             'case')
    required = _PRE_EFFECT if pre else _SETTLED
    _require(type(value.references) is tuple and len(value.references) == len(required),
             'references_type')
    names, identities = [], []
    for entry in value.references:
        _require(type(entry) is tuple and len(entry) == 2, 'reference_entry')
        name, ref = entry
        _require(type(name) is str and type(ref) is EvidenceReference, 'reference_type')
        _require(all(type(n) is int and 0 < n <= 2**63 - 1
                     for n in (ref.device, ref.inode, ref.size))
                 and _hex(ref.sha256, 64), 'reference_value')
        names.append(name)
        identities.append((ref.device, ref.inode))
    _require(len(names) == len(set(names)) and set(names) == required, 'reference_names')
    _require(len(identities) == len(set(identities)), 'reference_alias')


def _object(value):
    _check(value)
    return dict(schema=SCHEMA, packet=value.packet, lane_nonce=value.lane_nonce,
                attempt=value.attempt, boot=value.boot, case_nonce=value.case_nonce,
                disposition=value.disposition, references={name: dict(
                    device=ref.device, inode=ref.inode, size=ref.size,
                    sha256=ref.sha256) for name, ref in value.references})


def encode(commitment):
    """Encode a closed value, without validating the evidence it describes."""
    raw = json.dumps(_object(commitment), sort_keys=True, separators=(',', ':'),
                     ensure_ascii=True).encode('ascii')
    _require(len(raw) <= MAX_COMMITMENT, 'size')
    return raw


def _unique(pairs):
    result = {}
    for key, value in pairs:
        _require(key not in result, 'duplicate_key')
        result[key] = value
    return result


def _parse(raw):
    _require(type(raw) is bytes and 0 < len(raw) <= MAX_COMMITMENT, 'bytes')
    try:
        value = json.loads(raw.decode('ascii'), object_pairs_hook=_unique)
    except (UnicodeError, ValueError, RecursionError) as exc:
        raise CustodyError('evidence_commitment_json') from exc
    _require(type(value) is dict and set(value) == _KEYS
             and value['schema'] == SCHEMA, 'schema')
    refs = value['references']
    _require(type(refs) is dict, 'references_type')
    entries = []
    for name, ref in sorted(refs.items()):
        _require(type(ref) is dict and set(ref) == _REF_KEYS, 'reference_schema')
        entries.append((name, EvidenceReference(**ref)))
    result = EvidenceCommitment(value['packet'], value['lane_nonce'], value['attempt'],
                                value['boot'], value['case_nonce'],
                                value['disposition'], tuple(entries))
    _require(encode(result) == raw, 'canonical')
    return result


def decode(raw, expected):
    """Compare bytes to independently supplied strict context and references."""
    _check(expected, expected=True)
    result = _parse(raw)
    actual = _object(result)
    independent = EvidenceCommitment(
        expected.packet, expected.lane_nonce, expected.attempt, expected.boot,
        expected.case_nonce, expected.disposition, expected.references)
    _require(actual == _object(independent), 'expected_mismatch')
    return result


def _marker(raw, value):
    result = ('D16-HELD-LANE ' + value.lane_nonce + ' ' +
              hashlib.sha256(raw).hexdigest() + '\n').encode('ascii')
    _require(len(result) == MARKER_SIZE, 'marker_size')
    return result


def marker(raw, expected):
    """Commit to canonical envelope bytes, never to the older lane payload."""
    return _marker(raw, decode(raw, expected))


def verify_marker(marker_bytes, raw, expected):
    """Require exactly one complete marker and independently matched lane."""
    _require(type(marker_bytes) is bytes and len(marker_bytes) == MARKER_SIZE,
             'marker_size')
    value = decode(raw, expected)
    _require(marker_bytes == _marker(raw, value), 'marker_mismatch')
    return value
