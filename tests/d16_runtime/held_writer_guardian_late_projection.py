"""Pure late enrollment from the accepted original guardian observation."""
from copy import deepcopy
from dataclasses import asdict

from . import held_writer_creation_wire as creation_wire
from . import held_writer_guardian_transport_codec as transport_codec
from .held_writer_creation_enrollment_wire import (
    EnrollmentIdentity, EnrollmentRecorder, GuardianEnrollment,
    SCHEMA, _CONTEXT, _canonical, _digest, _enrollment, decode,
)

from .held_writer_guardian_identity import GuardianObservation, _row, _identity, _path
from .held_writer_guardian_transport_codec import _late_bindings
from .held_writer_guardian_transport_projection import (
    GuardianTransportProjection, digest, identity, require,
)


class LateGuardianTransportProjection(GuardianTransportProjection):
    """Enroll only accepted original metadata, never caller guardian identity.

    No publication or process custody follows from this separate frozen fact.
    The inherited projection retains original wait, EOF and artifact ordering.
    """
    def __init__(self, host, supervisor, *, expected, attempt, guardian_executable):
        require(type(expected) is dict and 'guardian' not in expected,
                'late context excludes guardian')
        super().__init__(host, supervisor, expected=expected, attempt=attempt)
        require(type(guardian_executable) is str
                and self.probe.expected_executable == guardian_executable,
                'independent guardian executable')
        self.guardian_executable = guardian_executable
        self._frozen_context = deepcopy(self.expected)
        self._frozen_executable = guardian_executable
        self.enrollment = None
        self._context()

    def _context(self):
        require(self.expected == self._frozen_context
                and self.guardian_executable == self._frozen_executable,
                'frozen late context')
        require(self.probe.expected_executable == self._frozen_executable,
                'configured executable drift')
        _late_bindings(self._frozen_context)
        require(_path(self._frozen_executable)
                and not self._frozen_executable.startswith('//'),
                'canonical guardian executable')
        inner = self._frozen_context['inner']
        expected_inner = {key: self.inner.get('ppid' if key == 'parent' else key)
                          for key in inner}
        require(inner == expected_inner, 'independent inner identity')

    def _source(self, outcome):
        self._capture_observations(outcome)
        self._context()
        h, probe = self.host, self.probe
        require(h.guardian_identity is probe and probe.used and probe.error is None
                and type(probe.observation) is GuardianObservation
                and probe.observation is h.guardian_observation,
                'accepted late metadata')
        observed = probe.observation
        for row in (observed.before, observed.after, observed.inner):
            _row(row, self._frozen_context['boot'])
        require(_identity(observed.before) == _identity(observed.after)
                and observed.before.executable == self._frozen_executable
                and observed.before.parent == observed.inner.pid
                and observed.before.pid != observed.inner.pid,
                'stable late original identity')
        self.expected = dict(deepcopy(self._frozen_context),
                             guardian=identity(observed.before))
        try:
            super()._source(outcome)
        except BaseException:
            self.expected = deepcopy(self._frozen_context)
            raise

    def project(self, outcome):
        raw = super().project(outcome)
        context = self.expected
        self.enrollment = GuardianEnrollment(
            **{key: context[key] for key in ('packet', 'attempt', 'lane_nonce',
                'case_nonce', 'boot', 'claim_sha256', 'clock_domain')},
            recorder=EnrollmentRecorder(**context['recorder']),
            inner=EnrollmentIdentity(**context['inner']),
            guardian=EnrollmentIdentity(**context['guardian']),
            guardian_executable=self._frozen_executable,
            transport_sha256=digest(raw))
        return raw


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
