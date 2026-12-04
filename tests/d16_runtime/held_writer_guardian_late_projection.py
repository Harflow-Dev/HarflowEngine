"""Pure late enrollment from the accepted original guardian observation."""
from copy import deepcopy
from dataclasses import dataclass

from .held_writer_guardian_identity import GuardianObservation, _row, _identity, _path
from .held_writer_guardian_transport_codec import _late_bindings
from .held_writer_guardian_transport_projection import (
    GuardianTransportProjection, digest, identity, require,
)


@dataclass(frozen=True)
class EnrollmentIdentity:
    pid: int
    parent: int
    uid: int
    boot: str
    start_seconds: int
    start_microseconds: int
    executable: str


@dataclass(frozen=True)
class EnrollmentRecorder:
    device: int
    inode: int
    uid: int
    mode: int


@dataclass(frozen=True)
class GuardianEnrollment:
    packet: str
    attempt: str
    lane_nonce: str
    case_nonce: str
    boot: str
    claim_sha256: str
    clock_domain: str
    recorder: EnrollmentRecorder
    inner: EnrollmentIdentity
    guardian: EnrollmentIdentity
    guardian_executable: str
    transport_sha256: str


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
