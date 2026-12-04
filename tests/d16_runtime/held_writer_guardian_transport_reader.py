"""Injected wrapper-local closed receipt read; no provider or release authority."""
from copy import deepcopy
from dataclasses import dataclass
import hashlib
import os

from .held_writer_guardian_transport_codec import MAX_BYTES, decode
from .held_writer_owner_handoff import Handoff
from .held_writer_private_claim_verify import (
    require, identity, directory, named, regular, stable,
)

NAME = 'held-guardian-transport.json'


@dataclass(frozen=True)
class Binding:
    """Caller-verified originals, never derived from the opened receipt."""
    parent_fd: int
    parent_path: str
    parent_identity: tuple
    recorder_fd: int
    recorder_name: str
    recorder_identity: tuple


@dataclass(frozen=True)
class RawReceipt:
    raw: bytes
    file_identity: tuple
    sha256: str


@dataclass(frozen=True)
class Receipt:
    raw: bytes
    file_identity: tuple
    sha256: str
    decoded: dict


class _Filesystem:
    def __init__(self, owner):
        self.owner = owner

    def __getattr__(self, name):
        def invoke(*args, **kwargs):
            owner = self.owner

            def observed():
                attempt = None
                if name == 'close':
                    attempt = dict(fd=args[0], returned=False)
                    owner.close_attempts.append(attempt)
                result = getattr(owner.fs, name)(*args, **kwargs)
                if attempt is not None:
                    attempt.update(returned=True, result=result)
                evidence = result
                if name == 'read' and type(result) is bytes:
                    evidence = result[:MAX_BYTES + 1]
                owner.effects[name] = dict(args=args, result=evidence)
                if name == 'open':
                    # Retain before the guard's post-call interruption check.
                    owner.handles.append(result)
                elif name == 'close' and result is None:
                    owner.closed.append(args[0])
                elif name == 'read':
                    record = owner.reads[-1]
                    if type(result) is bytes:
                        record['raw'] = (record['raw'] + result[:MAX_BYTES + 1])[:MAX_BYTES + 1]
                        if not result:
                            record['zero'] = True
                return result

            return owner.guard.call(observed)
        return invoke


class _Reader:
    """One use, exact injected ownership, and no cleanup after uncertainty.

    Binding and codec expectations require independently verified wrapper inputs.
    Successful close returns exactly None. An interrupted or failed close keeps
    the acquired handle registered, even when its actual state is uncertain.
    No descriptor or namespace is discovered, retried, reclaimed or removed.
    """
    def __init__(self, binding, *, filesystem, guard):
        require(type(binding) is Binding, 'verified wrapper binding')
        require(type(guard) is Handoff, 'exact wrapper-local handoff guard')
        self.binding, self.fs, self.guard = binding, filesystem, guard
        self.guarded_fs = _Filesystem(self)
        self.used = False
        self.handles, self.closed, self.reads, self.observed_named = [], [], [], []
        self.close_attempts = []
        self.effects = {}
        self.refusal = self.receipt = None

    def _binding(self, binding):
        b = self.binding
        require(binding is b, 'exact original wrapper binding')
        require(type(b.parent_fd) is int and b.parent_fd >= 0
                and type(b.recorder_fd) is int and b.recorder_fd >= 0
                and b.parent_fd != b.recorder_fd, 'original directory descriptors')
        require(type(b.parent_path) is str and b.parent_path.startswith('/')
                and os.path.normpath(b.parent_path) == b.parent_path
                and '\x00' not in b.parent_path, 'verified original parent path')
        require(type(b.recorder_name) is str and b.recorder_name not in ('', '.', '..')
                and '/' not in b.recorder_name and '\x00' not in b.recorder_name,
                'verified recorder leaf')
        for pin in (b.parent_identity, b.recorder_identity):
            require(type(pin) is tuple and len(pin) == 4
                    and all(type(v) is int for v in pin)
                    and pin[0] > 0 and pin[1] > 0
                    and pin[2:] == (503, 0o40700), 'private directory pin')
        require(b.parent_identity[:2] != b.recorder_identity[:2],
                'distinct original parent and recorder')
        self._expectations(b)

    def _directories(self):
        b, fs = self.binding, self.guarded_fs
        directory(fs, b.parent_fd, b.parent_identity)
        require(identity(fs.path_stat(b.parent_path)) == b.parent_identity,
                'original named parent')
        directory(fs, b.recorder_fd, b.recorder_identity)
        require(identity(named(fs, b.parent_fd, b.recorder_name, b.recorder_fd,
                               self.observed_named)) == b.recorder_identity,
                'original named recorder')

    def _open(self):
        fs, b = self.guarded_fs, self.binding
        fd = fs.open(NAME, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK
                     | os.O_CLOEXEC, dir_fd=b.recorder_fd)
        require(type(fd) is int and fd >= 0
                and fd not in (b.parent_fd, b.recorder_fd)
                and self.handles.count(fd) == 1, 'exact newly owned descriptor')
        return fd

    def _read(self, fd):
        fs, b = self.guarded_fs, self.binding
        before = regular(fs, fd, 0o600)
        require(type(before.st_size) is int and 0 < before.st_size <= MAX_BYTES,
                'bounded receipt size')
        record = dict(fd=fd, metadata=stable(before), raw=b'', zero=False)
        self.reads.append(record)
        for _ in range(before.st_size + 1):
            remaining = before.st_size + 1 - len(record['raw'])
            chunk = fs.read(fd, remaining)
            require(type(chunk) is bytes and len(chunk) <= remaining,
                    'bounded receipt read')
            if not chunk:
                break
            require(len(record['raw']) <= before.st_size, 'receipt grew')
        require(record['zero'] and len(record['raw']) == before.st_size,
                'actual read-zero and exact size')
        after = named(fs, b.recorder_fd, NAME, fd, self.observed_named)
        require(stable(before) == stable(after), 'stable receipt metadata')
        return record['raw'], stable(before)

    def _read_once(self, binding):
        self._binding(binding)
        self._directories()
        first = self._open()
        raw, metadata = self._read(first)
        decoded = self._first_read(raw)
        self._directories()
        second = self._open()
        reread, current = self._read(second)
        require(current == metadata and reread == raw, 'independent original reread')
        require(stable(named(self.guarded_fs, binding.recorder_fd, NAME, first,
                             self.observed_named)) == metadata, 'original still named')
        self._directories()
        for fd in (first, second):
            require(fd in self.handles and fd not in self.closed,
                    'exact owned close')
            require(self.guarded_fs.close(fd) is None, 'positive owned close')
        return self._result(raw, metadata[:4], hashlib.sha256(raw).hexdigest(), decoded)

    def read(self, binding):
        require(not self.used, 'receipt reader already consumed')
        self.used = True
        try:
            result = self.guard.call(self._read_once, binding)
            self.receipt = result
            return result
        except BaseException as exc:
            if self.refusal is None:
                self.refusal = exc
            raise


class RawReader(_Reader):
    """Observe current fixed-leaf bytes; provide no enrollment or authority.

    The Binding must be independently reopened and verified. Authenticating a
    later commitment and comparing its recorder pin remain caller obligations.
    """
    def _expectations(self, binding):
        pass

    def _first_read(self, raw):
        return None

    def _result(self, raw, file_identity, sha256, decoded):
        return RawReceipt(raw, file_identity, sha256)


class Reader(_Reader):
    """Decode the first observation before independently reopening the file."""
    def __init__(self, binding, *, filesystem, guard, expected):
        super().__init__(binding, filesystem=filesystem, guard=guard)
        self.expected = deepcopy(expected)

    def _expectations(self, binding):
        require(type(self.expected) is dict and self.expected.get('recorder') ==
                dict(zip(('device', 'inode', 'uid', 'mode'), binding.recorder_identity)),
                'independent recorder expectation')

    def _first_read(self, raw):
        return decode(raw, expected=self.expected)

    def _result(self, raw, file_identity, sha256, decoded):
        return Receipt(raw, file_identity, sha256, decoded)
