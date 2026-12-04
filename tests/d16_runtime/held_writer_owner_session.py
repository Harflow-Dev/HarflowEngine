"""Injected owner-session observations; no native defaults or effect selector.

Ports are trusted read adapters, not authentication. In particular reopened_lock
must reopen the exact common directory and holder descriptor-relatively without
following links, and return descriptor-bound metadata and the complete bytes.
No callback may spawn, authenticate, acquire/release exclusion, or claim a run.
"""
from dataclasses import dataclass
import re
import stat
from typing import Callable

from .held_writer_lane import LaneBinding, ProcessIdentity


class Refusal(ValueError):
    pass


@dataclass(frozen=True)
class KernelIdentity:
    pid: int
    parent: int
    uid: int
    start_seconds: int
    start_microseconds: int
    boot: str


@dataclass(frozen=True)
class KernelRecord:
    identity: KernelIdentity
    status: int


@dataclass(frozen=True)
class Terminal:
    fd0_device: int
    group: int
    session: int


@dataclass(frozen=True)
class OwnerSample:
    terminal: Terminal
    identity: KernelIdentity


@dataclass(frozen=True)
class FileEvidence:
    device: int
    inode: int
    mode: int
    uid: int
    links: int


@dataclass(frozen=True)
class LockEvidence:
    lock: FileEvidence
    holder: FileEvidence
    holder_bytes: bytes
    no_follow: bool


@dataclass(frozen=True)
class InnerInput:
    outer: OwnerSample
    registered_boot: str
    lane: LaneBinding
    label: str
    lock_mode: int
    holder_mode: int
    packet_sha256: str
    nonce: str


@dataclass(frozen=True)
class GuardianInput:
    parent: KernelIdentity
    registered_boot: str
    group: int
    session: int


@dataclass(frozen=True)
class GuardianSample:
    identity: KernelIdentity
    parent: KernelIdentity
    pipes: tuple[FileEvidence, ...]
    group: int
    session: int


@dataclass(frozen=True)
class InnerSample:
    owner: OwnerSample
    parent: KernelIdentity
    lock: LockEvidence


@dataclass(frozen=True)
class GateResult:
    """Errors retain originals; invocation must rethrow an original interruption.

    Neither error nor close_error is an ordinary acceptance/disposition receipt.
    """
    value: OwnerSample | InnerSample | GuardianSample | None
    error: BaseException | None = None
    close_error: BaseException | None = None

    @property
    def accepted(self):
        return self.value is not None and self.error is None and self.close_error is None


@dataclass(frozen=True)
class SessionPorts:
    """Mandatory injected reads; only open_tty/close_tty manage a new read fd.

    fstat returns FileEvidence; tty_device returns only fd0 st_rdev. kernel
    returns KernelRecord for the requested exact PID. reopened_lock consumes
    the immutable InnerInput and owns closure of all of its reopened handles.
    It must retain any read/close failures rather than report positive evidence.
    No inherited lane descriptor is accepted or exposed by this interface.
    """
    fstat: Callable[[int], FileEvidence]
    tty_device: Callable[[], int]
    isatty: Callable[[int], bool]
    foreground: Callable[[int], int]
    open_tty: Callable[[], int]
    close_tty: Callable[[int], None]
    pid: Callable[[], int]
    ppid: Callable[[], int]
    uid: Callable[[], int]
    euid: Callable[[], int]
    group: Callable[[], int]
    session: Callable[[], int]
    boot: Callable[[], str]
    kernel: Callable[[int], KernelRecord]
    reopened_lock: Callable[[InnerInput], LockEvidence]



@dataclass(frozen=True)
class GuardianPorts:
    """Guardian-only injected reads; fd0 has no Terminal interface."""
    fstat: Callable[[int], FileEvidence]
    pid: Callable[[], int]
    ppid: Callable[[], int]
    uid: Callable[[], int]
    euid: Callable[[], int]
    group: Callable[[], int]
    session: Callable[[], int]
    boot: Callable[[], str]
    kernel: Callable[[int], KernelRecord]


def _require(ok, reason):
    if not ok:
        raise Refusal(reason)


def _positive(value):
    return type(value) is int and 0 < value <= 0x7fffffff


def _identity(value, boot):
    return (type(value) is KernelIdentity and _positive(value.pid)
            and _positive(value.parent) and type(value.uid) is int and value.uid == 503
            and type(value.start_seconds) is int and value.start_seconds >= 0
            and type(value.start_microseconds) is int
            and 0 <= value.start_microseconds < 1000000
            and type(boot) is str and bool(boot) and value.boot == boot)


def lane_process_identity(value: KernelIdentity) -> ProcessIdentity:
    """Convert checked birth to canonical decimal seconds.six-digit micros.

    The lane value excludes parent provenance; the outer KernelIdentity remains
    independently required for the full original-parent comparison.
    """
    _require(type(value) is KernelIdentity and _identity(value, value.boot),
             'checked_kernel_identity')
    return ProcessIdentity(value.pid, value.uid,
                           f'{value.start_seconds}.{value.start_microseconds:06d}',
                           value.boot)


def _record(ports, pid, boot):
    record = ports.kernel(pid)
    _require(type(record) is KernelRecord and _identity(record.identity, boot)
             and record.identity.pid == pid and type(record.status) is int
             and record.status in (1, 2, 3, 4), 'kernel_identity_or_status')
    return record.identity


def _process(ports, boot):
    _require(type(boot) is str and bool(boot) and ports.boot() == boot,
             'registered_boot')
    uid, euid = ports.uid(), ports.euid()
    _require(type(uid) is int and type(euid) is int and uid == 503 and euid == 503,
             'real_effective_uid')
    pid, parent = ports.pid(), ports.ppid()
    _require(_positive(pid) and _positive(parent), 'process_numbers')
    value = _record(ports, pid, boot)
    _require(value.parent == parent and ports.boot() == boot, 'process_parent_or_boot')
    return value


def _terminal(ports):
    fd, error, close_error, value = None, None, None, None
    try:
        _require(ports.isatty(0) is True, 'fd0_not_tty')
        group = ports.group()
        _require(_positive(group) and ports.foreground(0) == group, 'fd0_not_foreground')
        fd = ports.open_tty()
        _require(type(fd) is int and fd > 2, 'new_controlling_terminal_descriptor')
        _require(ports.isatty(fd) is True and ports.foreground(fd) == group,
                 'controlling_terminal_not_foreground')
        value = Terminal(ports.tty_device(), group, ports.session())
        _require(type(value.fd0_device) is int and value.fd0_device > 0
                 and _positive(value.session) and ports.group() == group,
                 'terminal_sample_shape_or_transition')
    except BaseException as exc:
        error = exc
    finally:
        if type(fd) is int and fd > 2:
            try:
                ports.close_tty(fd)
            except BaseException as exc:
                close_error = exc
    return value, error, close_error


def _run(ports, operation, terminal):
    _require(type(ports) is (SessionPorts if terminal else GuardianPorts),
             'closed_session_ports')
    value, error, close_error = None, None, None
    try:
        sample = None
        if terminal:
            sample, error, close_error = _terminal(ports)
        if error is None and close_error is None:
            value = operation(sample)
    except BaseException as exc:
        error = exc
    return GateResult(value if error is None and close_error is None else None,
                      error, close_error)


def outer_sample(ports: SessionPorts, registered_boot: str) -> GateResult:
    return _run(ports, lambda tty: OwnerSample(tty, _process(ports, registered_boot)), True)


def _file(value, kind, mode):
    return (type(value) is FileEvidence and type(value.device) is int and value.device >= 0
            and type(value.inode) is int and value.inode > 0
            and type(value.mode) is int and kind(value.mode)
            and stat.S_IMODE(value.mode) == mode and type(value.uid) is int
            and value.uid == 503 and type(value.links) is int and value.links > 0)


def _lane_input(expected, parent):
    lane = expected.lane
    _require(type(expected.packet_sha256) is str
             and re.fullmatch(r'[0-9a-f]{64}', expected.packet_sha256) is not None
             and type(expected.nonce) is str
             and re.fullmatch(r'[0-9a-f]{32}', expected.nonce) is not None,
             'packet_nonce_shape')
    _require(type(lane) is LaneBinding
             and lane.packet == expected.packet_sha256 and lane.nonce == expected.nonce
             and lane.wrapper == lane_process_identity(parent),
             'wrapper_envelope_parent')
    _require(type(expected.label) is str
             and re.fullmatch(r'[a-zA-Z0-9_.-]{1,80}', expected.label) is not None,
             'holder_label')


def _lock(value, expected, parent):
    lane = expected.lane
    pattern = (re.escape(expected.label).encode() + rb' [0-9]{4}-[0-9]{2}-[0-9]{2}T'
               + rb'[0-9]{2}:[0-9]{2}:[0-9]{2}Z pid=' + str(parent.pid).encode() + rb'\n')
    _require(type(value) is LockEvidence and value.no_follow is True
             and _file(value.lock, stat.S_ISDIR, expected.lock_mode)
             and _file(value.holder, stat.S_ISREG, expected.holder_mode)
             and value.holder.links == 1
             and (value.lock.device, value.lock.inode) == (lane.lock.device, lane.lock.inode)
             and (value.holder.device, value.holder.inode) == (lane.holder.device, lane.holder.inode)
             and type(value.holder_bytes) is bytes and value.holder_bytes == lane.holder_bytes
             and re.fullmatch(pattern, value.holder_bytes) is not None, 'reopened_lock_binding')


def inner_gate(ports: SessionPorts, expected: InnerInput) -> GateResult:
    def observe(tty):
        _require(type(expected) is InnerInput and type(expected.outer) is OwnerSample
                 and tty == expected.outer.terminal, 'terminal_binding_changed')
        own = _process(ports, expected.registered_boot)
        parent = _record(ports, own.parent, expected.registered_boot)
        _require(parent == expected.outer.identity and ports.ppid() == parent.pid
                 and ports.boot() == expected.registered_boot, 'original_parent_changed')
        _lane_input(expected, parent)
        lock = ports.reopened_lock(expected)
        _lock(lock, expected, parent)
        _require(ports.ppid() == parent.pid and ports.boot() == expected.registered_boot,
                 'parent_or_boot_transition')
        return InnerSample(OwnerSample(tty, own), parent, lock)
    return _run(ports, observe, True)


def guardian_gate(ports: GuardianPorts, expected: GuardianInput) -> GateResult:
    """Corroborate distinct FIFO shapes, not anonymous-pipe provenance.

    Exact inherited descriptor topology remains the guardian setup adapter gate.
    """
    def observe(_):
        _require(type(expected) is GuardianInput, 'guardian_input')
        own = _process(ports, expected.registered_boot)
        parent = _record(ports, own.parent, expected.registered_boot)
        _require(parent == expected.parent and ports.ppid() == parent.pid,
                 'guardian_original_supervisor')
        group, session = ports.group(), ports.session()
        _require(_positive(group) and _positive(session)
                 and (group, session) == (expected.group, expected.session), 'guardian_session')
        pipes = tuple(ports.fstat(fd) for fd in (0, 1, 2))
        _require(all(type(p) is FileEvidence and stat.S_ISFIFO(p.mode) for p in pipes)
                 and len({(p.device, p.inode) for p in pipes}) == 3, 'guardian_original_pipes')
        _require(tuple(ports.fstat(fd) for fd in (0, 1, 2)) == pipes
                 and ports.group() == group and ports.session() == session
                 and ports.ppid() == parent.pid and ports.boot() == expected.registered_boot,
                 'guardian_startup_transition')
        return GuardianSample(own, parent, pipes, group, session)
    return _run(ports, observe, False)
