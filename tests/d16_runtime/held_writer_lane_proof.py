"""Pure inner-proof framing and wrapper composition; no runtime defaults.

ExpectedProof is authenticated caller evidence, never decoded from the payload.
Its registry and allowed statuses must come from actual original-child custody.
"""
from dataclasses import dataclass
import hashlib
import json
import re

from .held_writer_lane import (ClaimState, Disposition, FileIdentity, LaneBinding,
                               OriginalWait, ProcessIdentity, ReleaseProof)
from .held_writer_supervisor import FinalReceipt
from .held_writer_collector_turn import Result
from .policy import CustodyError

from .held_writer_evidence_commitment import MAX_PAYLOAD


@dataclass(frozen=True)
class InnerPayload:
    binding: LaneBinding
    child: ProcessIdentity
    disposition: Disposition
    claim: ClaimState
    claim_path: str
    claim_bytes: bytes
    source_hashes: tuple[tuple[str, str], ...]
    original_waits: tuple[OriginalWait, ...]


@dataclass(frozen=True)
class CollectorChainIdentity:
    """Independently corroborated first original collector chain member."""
    pid: int
    parent: int
    uid: int
    boot: str
    start: str
    path: str


@dataclass(frozen=True)
class ExpectedProof:
    payload: InnerPayload
    required_originals: tuple[ProcessIdentity, ...]
    guardian: FinalReceipt | None
    collector: Result | None
    collector_absence_verified: bool
    pre_effect_settled: bool
    allowed_raw_statuses: tuple[tuple[ProcessIdentity, tuple[int, ...]], ...]
    guardian_original: ProcessIdentity | None = None
    collector_original: ProcessIdentity | None = None
    expected_case_nonce: str | None = None
    collector_chain_original: CollectorChainIdentity | None = None


@dataclass(frozen=True)
class TransportObservation:
    child_wait: OriginalWait
    stdout: bytes
    stderr: bytes
    stdout_eof_ns: int
    stderr_eof_ns: int
    reap_ns: int
    clock_domain: str


def _require(condition, reason):
    if not condition:
        raise CustodyError('lane_proof_' + reason)


def _ascii(value, maximum=4096):
    return (type(value) is str and 0 < len(value) <= maximum
            and all(32 <= ord(c) <= 126 for c in value))


def _hex(value, length):
    return type(value) is str and re.fullmatch('[0-9a-f]{' + str(length) + '}', value) is not None


def _path(value):
    return (_ascii(value) and value.startswith('/') and
            all(part not in ('', '.', '..') for part in value[1:].split('/')))


def _identity(value, boot, *, root_allowed=False):
    _require(type(value) is ProcessIdentity, 'identity_type')
    _require(type(value.pid) is int and 0 < value.pid <= 0x7fffffff
             and type(value.uid) is int and value.uid in ((0, 503) if root_allowed else (503,))
             and _ascii(value.start, 128) and _ascii(value.boot, 128)
             and value.boot == boot, 'identity')


def _normal(status):
    return type(status) is int and 0 <= status <= 0xff00 and status & 0xff == 0


def _raw(status):
    return (_normal(status) or type(status) is int and 0 < status < 0x100
            and status & 0x7f not in (0, 0x7f))


def _check(payload):
    _require(type(payload) is InnerPayload and type(payload.binding) is LaneBinding,
             'payload_type')
    b = payload.binding
    _require(type(b.wrapper) is ProcessIdentity, 'wrapper_type')
    boot = b.wrapper.boot
    _identity(b.wrapper, boot)
    _identity(payload.child, boot)
    _require(payload.child.pid != b.wrapper.pid and _hex(b.packet, 64)
             and _hex(b.nonce, 32), 'binding')
    for identity in (b.lock, b.holder):
        _require(type(identity) is FileIdentity
                 and type(identity.device) is int and 0 <= identity.device <= 2**64-1
                 and type(identity.inode) is int and 0 < identity.inode <= 2**64-1,
                 'file_identity')
    _require(type(b.holder_bytes) is bytes and 0 < len(b.holder_bytes) <= 8192,
             'holder_bytes')
    _require(type(payload.disposition) is Disposition and type(payload.claim) is ClaimState,
             'disposition')
    pre = payload.disposition is Disposition.PRE_EFFECT_REFUSAL
    _require(payload.claim is (ClaimState.ABSENT_UNCONSUMED if pre else ClaimState.VERIFIED_CONSUMED)
             and _path(payload.claim_path) and type(payload.claim_bytes) is bytes
             and len(payload.claim_bytes) <= 8192
             and (payload.claim_bytes == b'' if pre else bool(payload.claim_bytes)), 'claim')
    _require(type(payload.source_hashes) is tuple and 0 < len(payload.source_hashes) <= 128,
             'sources')
    paths = []
    for entry in payload.source_hashes:
        _require(type(entry) is tuple and len(entry) == 2 and _path(entry[0])
                 and _hex(entry[1], 64), 'source_entry')
        paths.append(entry[0])
    _require(paths == sorted(set(paths)), 'source_order')
    _require(type(payload.original_waits) is tuple and len(payload.original_waits) <= 128,
             'waits')
    pids = {payload.child.pid, b.wrapper.pid}
    roots = 0
    for wait in payload.original_waits:
        _require(type(wait) is OriginalWait, 'wait_type')
        _identity(wait.identity, boot, root_allowed=True)
        roots += wait.identity.uid == 0
        _require(roots <= 1, 'wait_root_count')
        _require(wait.identity.pid not in pids and _raw(wait.raw_status), 'wait_identity_status')
        pids.add(wait.identity.pid)


def _proc(identity):
    return dict(pid=identity.pid, uid=identity.uid, start=identity.start, boot=identity.boot)


def _object(payload):
    _check(payload)
    b = payload.binding
    return dict(version=1, packet=b.packet, nonce=b.nonce, wrapper=_proc(b.wrapper),
                child=_proc(payload.child), lock=dict(device=b.lock.device, inode=b.lock.inode),
                holder=dict(device=b.holder.device, inode=b.holder.inode),
                holder_hex=b.holder_bytes.hex(), disposition=payload.disposition.value,
                claim=dict(state=payload.claim.value, path=payload.claim_path,
                           bytes_hex=payload.claim_bytes.hex()),
                sources=[dict(path=p, sha256=h) for p, h in payload.source_hashes],
                waits=[dict(identity=_proc(w.identity), raw_status=w.raw_status)
                       for w in payload.original_waits])


def encode_payload(payload: InnerPayload) -> bytes:
    """Return canonical bounded bytes, without publishing them or a digest field."""
    raw = json.dumps(_object(payload), sort_keys=True, separators=(',', ':'),
                     ensure_ascii=True, allow_nan=False).encode('ascii')
    _require(len(raw) <= MAX_PAYLOAD, 'size')
    return raw


def _pairs(pairs):
    result = {}
    for key, value in pairs:
        _require(key not in result, 'duplicate_key')
        result[key] = value
    return result


def _keys(value, keys):
    _require(type(value) is dict and set(value) == set(keys.split()), 'schema')
    return value


def _read_proc(value):
    _keys(value, 'pid uid start boot')
    return ProcessIdentity(value['pid'], value['uid'], value['start'], value['boot'])


def _read_file(value):
    _keys(value, 'device inode')
    return FileIdentity(value['device'], value['inode'])


def _unhex(value):
    _require(type(value) is str and len(value) % 2 == 0
             and re.fullmatch('[0-9a-f]*', value) is not None, 'hex_bytes')
    return bytes.fromhex(value)


def _collector_identity(expected, roster):
    p = expected.payload
    original = expected.collector_original
    chain = expected.collector_chain_original
    _require(type(original) is ProcessIdentity and original in roster
             and original != expected.guardian_original, 'collector_original')
    _require(type(chain) is CollectorChainIdentity
             and type(chain.pid) is int and chain.pid == original.pid
             and type(chain.parent) is int and chain.parent == p.child.pid
             and type(chain.uid) is int and chain.uid == original.uid == 0
             and type(chain.boot) is str and chain.boot == original.boot == p.child.boot
             and type(chain.start) is str and chain.start == original.start
             and re.fullmatch(r'(0|[1-9][0-9]*)\.[0-9]{6}', chain.start) is not None
             and type(chain.path) is str and chain.path == '/usr/bin/sudo', 'collector_chain_original')


def _expected(expected):
    _require(type(expected) is ExpectedProof, 'expected_type')
    p = expected.payload
    _check(p)
    _require(type(expected.required_originals) is tuple
             and type(expected.allowed_raw_statuses) is tuple, 'registry_type')
    roster = expected.required_originals
    _require(len(roster) <= 128 and all(type(i) is ProcessIdentity for i in roster)
             and len({i.pid for i in roster}) == len(roster),
             'registry_duplicate')
    for identity in roster:
        _identity(identity, p.child.boot, root_allowed=True)
        _require(identity.pid not in (p.child.pid, p.binding.wrapper.pid), 'registry_self')
        _require(identity.uid == (0 if expected.collector is not None
                                 and identity == expected.collector_original else 503),
                 'registry_role_uid')
    _require(set(roster) == {w.identity for w in p.original_waits}, 'registry_complete')
    allowed = {}
    for entry in expected.allowed_raw_statuses:
        _require(type(entry) is tuple and len(entry) == 2, 'status_entry')
        identity, statuses = entry
        _require(identity in roster and identity not in allowed and type(statuses) is tuple
                 and bool(statuses) and all(_raw(s) for s in statuses), 'status_authority')
        allowed[identity] = statuses
    _require(set(allowed) == set(roster)
             and all(w.raw_status in allowed[w.identity] for w in p.original_waits), 'status_match')
    _require(type(expected.collector_absence_verified) is bool
             and type(expected.pre_effect_settled) is bool, 'custody_flags')
    if p.disposition is Disposition.PRE_EFFECT_REFUSAL:
        _require(expected.pre_effect_settled and expected.guardian is None
                 and expected.collector is None and expected.collector_absence_verified
                 and expected.guardian_original is None and expected.collector_original is None
                 and expected.expected_case_nonce is None
                 and expected.collector_chain_original is None,
                 'pre_effect_custody')
    else:
        g = expected.guardian
        _require(type(g) is FinalReceipt and type(g.raw) is bytes and bool(g.raw)
                 and _hex(expected.expected_case_nonce, 32)
                 and expected.expected_case_nonce != p.binding.nonce
                 and type(g.nonce) is str and g.nonce == expected.expected_case_nonce
                 and type(g.boot) is str and g.boot == p.child.boot
                 and g.guardian_return_allowed is True and g.disposition_complete is True,
                 'guardian_custody')
        _require(type(g.qualification_candidate) is bool
                 and type(expected.guardian_original) is ProcessIdentity
                 and expected.guardian_original in roster
                 and expected.guardian_original.uid == 503, 'guardian_original')
        guardian_wait = next(w for w in p.original_waits if w.identity == expected.guardian_original)
        _require(guardian_wait.raw_status == (0 if g.qualification_candidate else 76 << 8),
                 'guardian_status')
        if p.disposition is Disposition.SETTLED_HEALTHY:
            _require(g.qualification_candidate is True, 'healthy_guardian')
        c = expected.collector
        if c is not None:
            _require(type(c) is Result and all(type(getattr(c, name)) is bool for name in
                     ('attempted', 'creation_attempted', 'acquired', 'bound', 'raw_valid',
                      'metadata_valid', 'custody_settled', 'ready_adverse')),
                     'collector_type')
            _collector_identity(expected, roster)
        else:
            _require(expected.collector_original is None
                     and expected.collector_chain_original is None, 'collector_absent_original')
        _require((type(c) is Result and c.custody_settled is True
                  and not expected.collector_absence_verified)
                 or (c is None and expected.collector_absence_verified), 'collector_custody')
        if p.disposition is Disposition.SETTLED_HEALTHY:
            _require(type(c) is Result and c.attempted is True and c.creation_attempted is True
                     and c.acquired is True and c.bound is True and c.raw_valid is True
                     and c.metadata_valid is True and c.ready_adverse is False,
                     'healthy_collector')
            _require(next(w.raw_status for w in p.original_waits
                          if w.identity == expected.collector_original) == 0,
                     'healthy_collector_status')


def decode_payload(raw: bytes, expected: ExpectedProof) -> InnerPayload:
    """Verify untrusted bytes against separately authenticated complete evidence."""
    _expected(expected)
    _require(type(raw) is bytes and 0 < len(raw) <= MAX_PAYLOAD, 'size')
    try:
        value = json.loads(raw.decode('ascii'), object_pairs_hook=_pairs,
                           parse_float=lambda _: (_ for _ in ()).throw(ValueError('float')),
                           parse_constant=lambda _: (_ for _ in ()).throw(ValueError('constant')))
        _keys(value, 'version packet nonce wrapper child lock holder holder_hex disposition claim sources waits')
        _require(type(value['version']) is int and value['version'] == 1, 'version')
        claim = _keys(value['claim'], 'state path bytes_hex')
        _require(type(value['sources']) is list and type(value['waits']) is list, 'lists')
        sources = []
        for source in value['sources']:
            _keys(source, 'path sha256')
            sources.append((source['path'], source['sha256']))
        waits = []
        for wait in value['waits']:
            _keys(wait, 'identity raw_status')
            waits.append(OriginalWait(_read_proc(wait['identity']), wait['raw_status']))
        _require(type(value['disposition']) is int, 'disposition_type')
        payload = InnerPayload(
            LaneBinding(value['packet'], value['nonce'], _read_proc(value['wrapper']),
                        _read_file(value['lock']), _read_file(value['holder']), _unhex(value['holder_hex'])),
            _read_proc(value['child']), Disposition(value['disposition']), ClaimState(claim['state']),
            claim['path'], _unhex(claim['bytes_hex']), tuple(sources), tuple(waits))
        _require(encode_payload(payload) == raw, 'noncanonical')
        _require(payload == expected.payload, 'expected_binding')
        return payload
    except (ValueError, TypeError, KeyError, UnicodeError, RecursionError) as exc:
        raise CustodyError('lane_proof_decode') from exc


def compose_release(raw: bytes, observation: TransportObservation,
                    expected: ExpectedProof, *, clock_domain: str) -> ReleaseProof:
    """Append only the wrapper's actual wait after both original read-zero EOFs."""
    payload = decode_payload(raw, expected)
    wait = _transport(observation, payload, clock_domain)
    digest = hashlib.sha256(raw).hexdigest()
    marker = ('D16-HELD-LANE ' + payload.binding.nonce + ' ' + digest + '\n').encode('ascii')
    _require(type(observation.stdout) is bytes and observation.stdout == marker
             and type(observation.stderr) is bytes and observation.stderr == b'', 'frame')
    return _release(payload, expected, wait, digest)


def _transport(observation, payload, clock_domain):
    """Validate independently captured stream completion and original reap."""
    _require(type(observation) is TransportObservation and _ascii(clock_domain, 128)
             and observation.clock_domain == clock_domain, 'transport_clock')
    for value in (observation.stdout_eof_ns, observation.stderr_eof_ns, observation.reap_ns):
        _require(type(value) is int and 0 < value <= 2**63-1, 'transport_time')
    _require(max(observation.stdout_eof_ns, observation.stderr_eof_ns) < observation.reap_ns,
             'eof_before_reap')
    wait = observation.child_wait
    _require(type(wait) is OriginalWait and wait.identity == payload.child
             and _normal(wait.raw_status) and wait.raw_status >> 8 == payload.disposition.value,
             'original_reap')
    return wait


def _release(payload, expected, wait, digest):
    return ReleaseProof(payload.binding, payload.child, payload.disposition, payload.claim,
                        expected.required_originals + (payload.child,),
                        payload.original_waits + (wait,), digest)
