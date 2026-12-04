"""Injected one-use namespace sampling; no provider or no-effect authority.

The caller owns the descriptor and authenticates the original context and phase.
An absence receipt describes bounded observations, never historical non-consumption.
"""
from dataclasses import dataclass
import errno
import re

from .held_writer_owner_handoff import Context, Handoff
from .held_writer_private_claim import Binding, _binding
from .held_writer_private_claim_verify import require, identity

PHASES = ('inner_pre_claim', 'wrapper_post_inner')


@dataclass(frozen=True)
class Receipt:
    context: Context
    binding: Binding
    attempt: str
    packet_sha256: str
    lane_nonce: str
    phase: str
    parent_fd: int
    parent_identity: tuple
    observations: tuple


class Probe:
    """Fake/injected ports only; retain raw failures and never close or retry.

    filesystem supplies fstat, no-follow path_stat and POSIX-shaped stat. The
    descriptor must already be independently authenticated and remain caller-owned.
    attempt is an independently captured canonical immutable attempt identifier.
    """
    def __init__(self, context, binding, *, attempt, packet_sha256, lane_nonce,
                 parent_fd, phase, filesystem, guard):
        require(type(context) is Context and type(binding) is Binding
                and context.binding is binding, 'original typed private binding')
        _binding(binding)
        require(type(guard) is Handoff and guard.context is context,
                'original context handoff guard')
        require(type(attempt) is str and re.fullmatch('[0-9a-f]{32}', attempt)
                and type(parent_fd) is int and parent_fd >= 0,
                'original attempt and preopened descriptor')
        require(type(phase) is str and phase in PHASES, 'exact named phase')
        require(type(packet_sha256) is str and packet_sha256 == binding.packet_sha256
                and type(lane_nonce) is str and lane_nonce == binding.lane_nonce,
                'independent packet and lane pins')
        require(binding.parent_identity[3] == 0o40700, 'exact private parent mode')
        self.context, self.binding, self.attempt = context, binding, attempt
        self.packet_sha256, self.lane_nonce = packet_sha256, lane_nonce
        self.parent_fd, self.phase = parent_fd, phase
        self.fs, self.guard = filesystem, guard
        self.used = False
        self.observations = []
        self.refusal = self.receipt = None

    def _sample(self, operation, *args, **kwargs):
        def observed():
            try:
                value = getattr(self.fs, operation)(*args, **kwargs)
            except BaseException as exc:
                self.observations.append((operation, args, tuple(kwargs.items()),
                                          'exception', exc))
                raise
            self.observations.append((operation, args, tuple(kwargs.items()),
                                      'returned', value))
            return value
        return self.guard.call(observed)

    def _parent(self):
        expected = self.binding.parent_identity
        require(identity(self._sample('fstat', self.parent_fd)) == expected,
                'original descriptor parent')
        require(identity(self._sample('path_stat', self.binding.parent_path)) == expected,
                'original named parent')

    def _absent(self, name):
        try:
            self._sample('stat', name, dir_fd=self.parent_fd, follow_symlinks=False)
        except OSError as exc:
            self.guard.check_interruption()
            require(type(exc.errno) is int and exc.errno == errno.ENOENT,
                    'actual named ENOENT required')
            return
        require(False, 'private name observed present')

    def _observe(self):
        b = self.binding
        self._parent()
        for _ in range(2):
            for name in (b.claim_name, b.case_name, b.recorder_name):
                self._absent(name)
            self._parent()
        return Receipt(self.context, b, self.attempt, self.packet_sha256,
                       self.lane_nonce, self.phase, self.parent_fd,
                       b.parent_identity, tuple(self.observations))

    def observe(self, context, *, attempt, packet_sha256, lane_nonce, phase):
        require(not self.used, 'absence probe already consumed')
        self.used = True
        try:
            require(context is self.context and type(attempt) is str
                    and attempt == self.attempt,
                    'original observation context and attempt')
            require(type(packet_sha256) is str and packet_sha256 == self.packet_sha256
                    and type(lane_nonce) is str and lane_nonce == self.lane_nonce
                    and type(phase) is str and phase == self.phase,
                    'original observation packet lane and phase')
            result = self.guard.call(self._observe)
            self.receipt = result
            return result
        except BaseException as exc:
            self.refusal = exc
            raise
