"""Injected single original inner-child port; no native provider or launcher."""
from dataclasses import dataclass
from typing import Callable

from .held_writer_inner_envelope import encode_inner
from .held_writer_lane import BoundLock, OriginalWait, ProcessIdentity
from .held_writer_lane_proof import TransportObservation
from .held_writer_owned_transport import OwnedCapture
from .held_writer_owner_handoff import (
    AuthResult, Classification, Context, Envelope, Handoff, InnerSpec,
)
from .held_writer_owner_session import (
    KernelIdentity, OwnerSample, Terminal, lane_process_identity,
)
from .policy import CustodyError

_CAPTURE_SPAWN = OwnedCapture.spawn
_CAPTURE_DRAIN = OwnedCapture.drain
_CAPTURE_TIMING = OwnedCapture.proof_timing


@dataclass(frozen=True)
class Launch:
    """Packet-fixed configuration; no request-derived cwd or environment."""
    cwd: str
    env: tuple[tuple[str, str], ...]


@dataclass(frozen=True)
class ChildObservation:
    """Positive injected live kernel observation, not a received child marker."""
    identity: KernelIdentity
    executable: str
    group: int
    session: int
    status: int
    effective_uid: int


@dataclass(frozen=True)
class CaptureBinding:
    """Inspected factory attests all nested callbacks share this original guard.

    Native callbacks must retain raw originals before post-effect guard checks.
    This value alone cannot authenticate a provider or prove POSIX behavior.
    """
    capture: OwnedCapture
    guard: Handoff
    clock_domain: str


@dataclass(frozen=True)
class Ports:
    """All providers are injected; none is called during construction.

    terminal rereads the actual controlling Terminal, including fd0. observe
    samples the retained original's live kernel identity, executable and euid.
    build_argv returns fixed packet arguments with the supplied ASCII bytes as
    the sole final envelope argument. capture_factory supplies an unused capture
    with guarded callbacks and the independently verified clock adapter pin.
    """
    terminal: Callable[[], Terminal]
    observe: Callable[[object], ChildObservation]
    build_argv: Callable[[bytes], tuple]
    capture_factory: Callable[[Handoff], CaptureBinding]


def _require(value, reason):
    if not value:
        raise CustodyError('inner_child_' + reason)


def _path(value):
    return (type(value) is str and value.startswith('/') and '\x00' not in value
            and all(part not in ('', '.', '..') for part in value[1:].split('/')))


class InnerChild:
    """One-use custody owner; failures retain capture and never retry or clean up.

    A successful wait supplies transport facts only, never release authority.
    The independent proof reader remains responsible for framing and semantics.
    """
    def __init__(self, *, spec, authentication, context, outer, registered_boot,
                 label, packet, nonce, guard, ports, launch, expected_executable,
                 deadline_ns, clock_domain, proof_timing=True):
        _require(type(ports) is Ports and type(guard) is Handoff, 'typed_ports_guard')
        _require(type(launch) is Launch and _path(launch.cwd)
                 and type(launch.env) is tuple, 'launch_configuration')
        _require(all(type(entry) is tuple and len(entry) == 2
                     and all(type(s) is str and '\x00' not in s for s in entry)
                     and entry[0] and '=' not in entry[0] for entry in launch.env)
                 and len(dict(launch.env)) == len(launch.env), 'closed_environment')
        _require(_path(expected_executable) and type(deadline_ns) is int
                 and 0 < deadline_ns <= 2**63 - 1 and proof_timing is True,
                 'capture_budget_and_timing')
        _require(type(clock_domain) is str and 0 < len(clock_domain) <= 128
                 and all(32 <= ord(c) <= 126 for c in clock_domain), 'clock_pin')
        self.spec, self.authentication, self.context = spec, authentication, context
        self.outer, self.boot = outer, registered_boot
        self.label, self.packet, self.nonce = label, packet, nonce
        self.guard, self.ports, self.launch = guard, ports, launch
        self.executable, self.deadline_ns = expected_executable, deadline_ns
        self.clock_domain = clock_domain
        self._envelope = spec.envelope if type(spec) is InnerSpec else None
        self._stage_one = self._envelope.binding if type(self._envelope) is Envelope else None
        self.capture = self.child_observation = self.identity = None
        self.original_wait = self.observation = self.decoded_returncode = None
        self.encoded = self.lock = self.refusal = None
        self._started = self._waited = False

    def _provenance(self):
        spec, auth, context = self.spec, self.authentication, self.context
        _require(type(context) is Context and self.guard.context is context
                 and type(spec) is InnerSpec and spec.context is context
                 and spec.authentication is auth and self.guard.authentication is auth
                 and type(auth) is AuthResult and auth.context is context
                 and auth.classification is Classification.ACCEPTED
                 and type(spec.envelope) is Envelope and spec.envelope is self._envelope
                 and spec.envelope.context is context
                 and spec.envelope.binding is self._stage_one, 'original_provenance')
        _require(type(self.outer) is OwnerSample and type(self.outer.terminal) is Terminal
                 and type(self.outer.identity) is KernelIdentity
                 and self.outer.identity.boot == self.boot, 'original_outer')

    def _call(self, function, *args, **kwargs):
        return self.guard.call(function, *args, **kwargs)

    def start(self, lock):
        if self.refusal is not None:
            raise self.refusal
        _require(not self._started, 'already_started')
        self._started = True
        try:
            self.guard.check_interruption()
            self._provenance()
            _require(type(lock) is BoundLock and lock.parent_handle is not None
                     and lock.lock_handle is not None, 'acquired_lock')
            self.lock = lock
            self.encoded = encode_inner(
                self.spec, lock, outer=self.outer, registered_boot=self.boot,
                label=self.label, expected_packet_sha256=self.packet,
                expected_lane_nonce=self.nonce, context=self.context)
            return self._spawn()
        except BaseException as exc:
            self.refusal = exc
            raise

    def _spawn(self):
        argv = self._call(self.ports.build_argv, self.encoded)
        _require(type(argv) is tuple and len(argv) >= 2 and argv[0] == self.executable
                 and argv[-1] is self.encoded
                 and self.encoded.decode('ascii') not in argv[:-1]
                 and all(type(a) is str and '\x00' not in a for a in argv[:-1]),
                 'dedicated_envelope_argument')
        binding = self._call(self.ports.capture_factory, self.guard)
        _require(type(binding) is CaptureBinding and binding.guard is self.guard
                 and binding.clock_domain == self.clock_domain
                 and type(binding.capture) is OwnedCapture, 'capture_binding')
        self.capture = binding.capture
        _require(not self.capture._started and not self.capture._drained
                 and self.capture.original is None and self.capture.refusal is None
                 and self.capture._proof_timing is True
                 and not {'spawn', 'drain', 'proof_timing'} & vars(self.capture).keys()
                 and OwnedCapture.spawn is _CAPTURE_SPAWN
                 and OwnedCapture.drain is _CAPTURE_DRAIN
                 and OwnedCapture.proof_timing is _CAPTURE_TIMING, 'unused_capture')
        terminal = self._call(self.ports.terminal)
        _require(type(terminal) is Terminal and terminal == self.outer.terminal,
                 'terminal_changed')
        self._call(self.capture.spawn, argv, cwd=self.launch.cwd,
                   env=dict(self.launch.env), stdin=None, stdin_policy='inherited',
                   deadline_ns=self.deadline_ns, stdout_cap=112, stderr_cap=4096)
        self.child_observation = self._call(self.ports.observe, self.capture.original)
        self.identity = self._identity(self.child_observation)
        return self.identity

    def _identity(self, value):
        _require(type(value) is ChildObservation and type(value.identity) is KernelIdentity,
                 'positive_child_observation')
        identity = lane_process_identity(value.identity)
        _require(value.identity.parent == self.outer.identity.pid
                 and identity.pid == self.capture.original.pid
                 and identity.pid != self.outer.identity.pid and identity.boot == self.boot
                 and type(value.effective_uid) is int and value.effective_uid == 503
                 and type(value.executable) is str and value.executable == self.executable
                 and type(value.group) is int and value.group == self.outer.terminal.group
                 and type(value.session) is int and value.session == self.outer.terminal.session
                 and type(value.status) is int and value.status in (1, 2, 3, 4),
                 'original_child_identity')
        return identity

    def wait_original(self, child):
        if self.refusal is not None:
            raise self.refusal
        _require(not self._waited, 'already_waited')
        self._waited = True
        try:
            self.guard.check_interruption()
            _require(self._started and type(child) is ProcessIdentity
                     and child is self.identity and self.capture is not None,
                     'exact_issued_identity')
            self._call(self.capture.drain)
            timing = self._call(self.capture.proof_timing)
            wait = OriginalWait(child, timing['raw_wait_result'][1])
            self.decoded_returncode = timing['returncode']
            self.original_wait = wait
            self.observation = TransportObservation(
                wait, bytes(self.capture.captured['stdout']),
                bytes(self.capture.captured['stderr']), timing['stdout_eof_ns'],
                timing['stderr_eof_ns'], timing['reap_ns'], self.clock_domain)
            _require(self.observation.stderr == b'', 'adverse_stderr')
            return wait
        except BaseException as exc:
            self.refusal = exc
            raise
