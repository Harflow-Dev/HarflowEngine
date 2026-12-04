"""Pure creation/enrollment carrier; parsing confers no marker or custody authority.

The comparator requires externally authenticated committed bytes and reference.
Guardian identity is same-source enrollment corroboration, never an independent
observation. No publication, native provider, or effect selector is supplied.
"""
from dataclasses import asdict, dataclass
import hashlib
import json
import re

from . import held_writer_creation_wire as creation_wire
from . import held_writer_guardian_transport_codec as transport_codec
from .held_writer_guardian_late_projection import (
    EnrollmentIdentity, EnrollmentRecorder, GuardianEnrollment,
    LateGuardianTransportProjection,
)
from .held_writer_private_claim_verify import require

SCHEMA = 'd16-held-creation-enrollment-v1'
MAX_BYTES = 16384
_FIELDS = set(GuardianEnrollment.__dataclass_fields__)
_CONTEXT = ('packet', 'attempt', 'lane_nonce', 'case_nonce', 'boot',
            'claim_sha256', 'clock_domain', 'recorder', 'inner', 'guardian')


@dataclass(frozen=True)
class EnrollmentDerivedExpectation:
    """Authenticated enrollment-derived identity, not independent guardian proof."""
    enrollment: GuardianEnrollment
    creation_sha256: str
    record_sha256: str
    transport_sha256: str

    @property
    def expected(self):
        values = asdict(self.enrollment)
        return {key: values[key] for key in _CONTEXT}


def _digest(raw):
    return hashlib.sha256(raw).hexdigest()


def _canonical(value):
    return json.dumps(value, sort_keys=True, separators=(',', ':'),
                      ensure_ascii=True, allow_nan=False).encode('ascii')


def _pairs(items):
    result = {}
    for key, value in items:
        require(key not in result, 'duplicate enrollment record key')
        result[key] = value
    return result


def _enrollment(value):
    require(type(value) is dict and set(value) == _FIELDS, 'closed enrollment')
    context = {key: value[key] for key in _CONTEXT}
    transport_codec._late_bindings({key: context[key] for key in _CONTEXT
                                    if key != 'guardian'})
    transport_codec._binding_values(context, context['boot'])
    transport_codec._hex(value['transport_sha256'], 64)
    executable = value['guardian_executable']
    require(type(executable) is str and executable == value['guardian']['executable'],
            'enrolled exact guardian executable')
    return GuardianEnrollment(**{key: value[key] for key in _FIELDS
        - {'inner', 'guardian', 'recorder'}},
        inner=EnrollmentIdentity(**value['inner']),
        guardian=EnrollmentIdentity(**value['guardian']),
        recorder=EnrollmentRecorder(**value['recorder']))


def _sections(record):
    require(type(record) is dict
            and set(record) == {'schema', 'creation_hex', 'enrollment'}
            and record['schema'] == SCHEMA, 'closed creation enrollment record')
    encoded = record['creation_hex']
    require(type(encoded) is str and 0 < len(encoded) <= 8192
            and re.fullmatch('(?:[0-9a-f]{2})+', encoded) is not None,
            'exact lowercase creation hex')
    raw = bytes.fromhex(encoded)
    require(raw.hex() == encoded, 'creation rehex equality')
    creation = creation_wire.decode(raw)
    enrollment = _enrollment(record['enrollment'])
    for source, target in (('packet', 'packet_sha256'), ('attempt', 'attempt'),
            ('lane_nonce', 'lane_nonce'), ('case_nonce', 'case_nonce'),
            ('boot', 'boot'), ('claim_sha256', 'claim_sha256')):
        require(getattr(enrollment, source) == creation[target],
                'cross-section ' + source)
    recorder = enrollment.recorder
    require((recorder.device, recorder.inode, recorder.uid, recorder.mode)
            == tuple(creation['recorder_identity']), 'cross-section recorder')
    return raw, creation, enrollment


def decode(raw):
    """Recognize only canonical closed structure; authenticate elsewhere first."""
    require(type(raw) is bytes and 0 < len(raw) <= MAX_BYTES,
            'bounded creation enrollment bytes')
    try:
        record = json.loads(raw.decode('ascii'), object_pairs_hook=_pairs)
        _sections(record)
        require(_canonical(record) == raw, 'canonical creation enrollment bytes')
    except (ValueError, TypeError, UnicodeError, RecursionError, OverflowError) as exc:
        require(False, 'invalid creation enrollment: ' + type(exc).__name__)
    return record


def encode(creation_projector, creation_receipt, late_projector, enrollment):
    """Encode only exact retained original projector objects and raw transport."""
    raw_creation = creation_wire.encode(creation_projector, creation_receipt)
    p = late_projector
    require(type(p) is LateGuardianTransportProjection and p.used is True
            and p.error is None and type(enrollment) is GuardianEnrollment
            and p.enrollment is enrollment and type(p.raw) is bytes
            and 0 < len(p.raw) <= transport_codec.MAX_BYTES,
            'exact completed original late enrollment')
    enrolled = _enrollment(asdict(enrollment))
    require(enrolled.transport_sha256 == _digest(p.raw), 'original transport hash')
    expected = {key: asdict(enrolled)[key] for key in _CONTEXT}
    require(p.expected == expected, 'retained original enrollment context')
    require(p.guardian_executable == p._frozen_executable
            == enrolled.guardian_executable, 'retained original guardian pin')
    document = transport_codec.decode(p.raw, expected=expected)
    require(document == p.document, 'retained original transport document')
    record = dict(schema=SCHEMA, creation_hex=raw_creation.hex(),
                  enrollment=asdict(enrolled))
    raw = _canonical(record)
    decode(raw)
    return raw


def compare(raw, *, binding, attempt, reopened, inner,
            guardian_executable, clock_domain, guardian_raw,
            guardian_reference_sha256, guardian_recorder_identity):
    """Build candidate from authenticated enrollment and independent wrapper pins.

    The caller verifies the original inner commitment and retained transport
    reference before calling. Hash pairing here does not authenticate either.
    """
    record = decode(raw)
    creation_raw, _, enrollment = _sections(record)
    comparison = creation_wire.compare(creation_raw, binding=binding,
                                       attempt=attempt, reopened=reopened)
    require(type(inner) is EnrollmentIdentity, 'independent original inner identity')
    transport_codec._identity(asdict(inner), binding.boot)
    require(enrollment.inner == inner and enrollment.guardian.parent == inner.pid
            and enrollment.guardian.uid == inner.uid == 503
            and enrollment.guardian.boot == inner.boot == binding.boot,
            'independent original inner and guardian parent')
    require(type(guardian_executable) is str
            and enrollment.guardian_executable == guardian_executable
            and enrollment.guardian.executable == guardian_executable,
            'independent admitted guardian executable')
    require(type(clock_domain) is str and enrollment.clock_domain == clock_domain,
            'independent clock pin')
    recorder = enrollment.recorder
    independent_recorder = creation_wire._identity(guardian_recorder_identity, 0o40700)
    require((recorder.device, recorder.inode, recorder.uid, recorder.mode)
            == reopened.recorder_identity == independent_recorder,
            'three-way recorder agreement')
    require(type(guardian_raw) is bytes and 0 < len(guardian_raw) <= transport_codec.MAX_BYTES,
            'bounded exact independently retained transport bytes')
    transport_codec._hex(guardian_reference_sha256, 64)
    digest = _digest(guardian_raw)
    require(digest == enrollment.transport_sha256 == guardian_reference_sha256,
            'retained transport enrollment and verified reference hash')
    result = EnrollmentDerivedExpectation(enrollment, comparison.creation_sha256,
                                          _digest(raw), digest)
    return result
