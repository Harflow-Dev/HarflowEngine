"""Injected one-use original guardian metadata corroboration; no system provider."""
from copy import deepcopy
from dataclasses import dataclass
import posixpath
import re

from .policy import CustodyError


def require(condition, reason):
    if not condition:
        raise CustodyError(reason)


@dataclass(frozen=True)
class GuardianKernelRow:
    pid: int
    parent: int
    uid: int
    euid: int
    boot: str
    start_seconds: int
    start_microseconds: int
    executable: str
    state: int


@dataclass(frozen=True)
class GuardianObservation:
    before: GuardianKernelRow
    after: GuardianKernelRow
    inner: GuardianKernelRow


def _path(value):
    return (type(value) is str and 0 < len(value) <= 1024
            and value.startswith('/') and posixpath.normpath(value) == value
            and all(32 <= ord(char) < 127 for char in value))


def _row(value, boot):
    require(type(value) is GuardianKernelRow, 'guardian metadata type')
    require(all(type(n) is int and 0 < n <= 2**31-1
                for n in (value.pid, value.parent)), 'guardian metadata pid')
    require(type(value.uid) is int and type(value.euid) is int
            and value.uid == value.euid == 503, 'guardian metadata uid')
    require(type(value.start_seconds) is int and 0 <= value.start_seconds < 2**63
            and type(value.start_microseconds) is int
            and 0 <= value.start_microseconds <= 999999, 'guardian metadata birth')
    require(type(value.boot) is str and value.boot == boot
            and re.fullmatch(r'[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}', boot),
            'guardian metadata boot')
    require(_path(value.executable), 'guardian metadata executable')
    require(type(value.state) is int and value.state in (1, 2, 3, 4),
            'guardian metadata live state')


def _identity(value):
    return (value.pid, value.parent, value.uid, value.euid, value.boot,
            value.start_seconds, value.start_microseconds, value.executable)


class GuardianIdentityProbe:
    """A fake-only port; executable and verified inner identity are external pins.

    query(child, inner, boot, deadline) returns GuardianObservation. Its two
    guardian rows bracket the executable check; inner independently corroborates
    the pinned parent. This carrier neither proves source entry nor publishes it.
    """
    def __init__(self, *, query, expected_executable):
        require(callable(query) and _path(expected_executable), 'guardian probe binding')
        self.query, self.expected_executable = query, expected_executable
        self.used = False
        self.observation = self.before_ns = self.after_ns = self.error = None

    def observe(self, *, child, keeper, snapshot, inner, boot, deadline,
                now_ns, guard, is_open):
        require(not self.used, 'guardian identity one-shot')
        self.used = True
        try:
            self._observe(child, keeper, snapshot, deepcopy(inner), boot,
                          deadline, now_ns, guard, is_open)
        except BaseException as exc:
            self.error = exc
            raise
        return self.observation

    @staticmethod
    def _bookend(child, keeper, snapshot, is_open, original):
        pid, pipes = original
        require(keeper.child is child and type(child.pid) is int and child.pid == pid
                and all(getattr(keeper, name) is pipe
                        and getattr(child, name) is pipe
                        for name, pipe in zip(('stdin', 'stdout', 'stderr'), pipes)),
                'guardian original child binding')
        require(keeper.close_started is False, 'guardian close started')
        current = keeper.snapshot
        require(is_open(current) and current.ready_frame == snapshot.ready_frame
                and current.ready_ns == snapshot.ready_ns, 'guardian open ready bookend')

    def _observe(self, child, keeper, snapshot, inner, boot, deadline,
                 now_ns, guard, is_open):
        pid = getattr(child, 'pid', None)
        pipes = tuple(getattr(child, name, None) for name in ('stdin', 'stdout', 'stderr'))
        require(type(pid) is int and 0 < pid <= 2**31-1
                and all(pipe is not None for pipe in pipes)
                and len({id(pipe) for pipe in pipes}) == 3, 'guardian original allocation')
        original = (pid, pipes)
        self._bookend(child, keeper, snapshot, is_open, original)
        self.before_ns = now_ns()
        require(type(deadline) is int and type(self.before_ns) is int
                and 0 < self.before_ns < deadline <= 2**63-1, 'guardian probe deadline')
        def capture():
            self.observation = self.query(child, deepcopy(inner), boot, deadline)
            return self.observation
        guard.call(capture)
        self.after_ns = now_ns()
        require(type(self.after_ns) is int
                and self.before_ns <= self.after_ns < deadline, 'guardian probe clock')
        self._bookend(child, keeper, snapshot, is_open, original)
        value = self.observation
        require(type(value) is GuardianObservation, 'guardian observation type')
        for row in (value.before, value.after, value.inner):
            _row(row, boot)
        require(_identity(value.before) == _identity(value.after), 'guardian identity drift')
        require(value.before.pid == pid and value.before.parent == inner['pid']
                and value.before.pid != inner['pid']
                and value.before.executable == self.expected_executable,
                'guardian original identity')
        require(_identity(value.inner) == (inner['pid'], inner['ppid'], inner['uid'], 503,
                inner['boot'], inner['start_seconds'], inner['start_microseconds'],
                inner['executable']), 'guardian inner corroboration')
