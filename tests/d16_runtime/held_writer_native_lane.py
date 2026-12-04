"""Injected descriptor-relative lane primitives. No native adapter is supplied."""
from dataclasses import asdict, dataclass
from datetime import datetime
from enum import Enum
import errno
import json
import re

from .held_writer_lane import (BoundLock, FileIdentity, LaneBinding, ProcessIdentity,
                               WrapperAudit, _hex, _identity, _positive)

LOCK_NAME = 'build-lane.lock'
HOLDER_NAME = 'holder'


@dataclass(frozen=True)
class NodeStat:
    """mode contains permission bits only, excluding file-kind bits."""
    identity: FileIdentity
    uid: int
    mode: int
    kind: str
    nlink: int


@dataclass(frozen=True)
class ParentBinding:
    handle: object
    identity: FileIdentity
    verify: object


class AcquisitionRefused(RuntimeError):
    """Invalid acquisition pins were refused before mkdir."""


@dataclass(frozen=True)
class InterruptionEvidence:
    stage: str
    exception_type: str
    acquisition_attempted: bool
    unlink_attempted: bool
    rmdir_attempted: bool
    disposition: str


class RetainedError(RuntimeError):
    """Acquisition may have occurred; no cleanup is permitted."""


class RemovalUncertain(RetainedError):
    """An attempted removal lacks original-descriptor corroboration."""


def _json_value(value):
    if type(value) is bytes:
        return value.hex()
    if isinstance(value, Enum):
        return value.value
    raise TypeError('unsupported audit value')


class NativeLanePorts:
    """Only filesystem ports; caller supplies all operations and parent checks.

    fs uses mkdir(parent,name,mode), stat(parent,name,nofollow=True),
    open(parent,name,kind=...,nofollow=True,cloexec=True,exclusive=...,mode=...),
    fstat(handle), read(handle,limit), write(handle,bytes), listdir(handle),
    fsync(handle), close(handle), unlink(parent,name), rmdir(parent,name).
    exclusive regular open must permit readback on the same descriptor.
    read must return the complete file (up to limit), independent of file offset.
    Parent verify callbacks positively establish the canonical path and descriptor.
    """

    def __init__(self, fs, workspace: ParentBinding, private: ParentBinding,
                 wrapper: ProcessIdentity, label: str, timestamp):
        if (type(workspace) is not ParentBinding or type(private) is not ParentBinding
                or workspace.identity == private.identity
                or not _identity(wrapper, wrapper.boot) or wrapper.uid != 503
                or type(label) is not str
                or re.fullmatch(r'[A-Za-z0-9_.-]{1,80}', label) is None):
            raise ValueError('invalid lane binding')
        self.fs, self.workspace, self.private = fs, workspace, private
        self.wrapper, self.label, self.timestamp = wrapper, label, timestamp
        self.lock = self.holder_handle = None
        self.directory_handle = self.audit_handle = None
        self.audit_closed = False
        self.attempted = self.audit_attempted = False
        self.audited = self.unlink_attempted = self.unlinked = False
        self.rmdir_attempted = self.removed = False
        self.refusal = None
        self.interruption_evidence = None
        self.disposition_evidence = None
        self.post_rmdir_state = 'unobserved'
        self.post_rmdir_stat = None

    def _interrupted(self, exc, stage):
        if self.interruption_evidence is None:
            uncertain = self.unlink_attempted or self.rmdir_attempted
            self.interruption_evidence = InterruptionEvidence(
                stage, type(exc).__name__[:80], self.attempted,
                self.unlink_attempted, self.rmdir_attempted,
                'removal-uncertain' if uncertain else 'retained')
            self.disposition_evidence = (RemovalUncertain if uncertain else RetainedError)(
                'interrupted filesystem operation')
        self.refusal = exc

    def _fail(self, reason, uncertain=False):
        if self.refusal is None:
            self.refusal = (RemovalUncertain if uncertain else RetainedError)(reason)
        raise self.refusal

    def _guard(self):
        if self.refusal is not None:
            raise self.refusal

    def _parent(self, parent, private=False):
        stat = self.fs.fstat(parent.handle)
        if (parent.verify() is not True or type(stat) is not NodeStat
                or stat.identity != parent.identity or stat.uid != 503
                or stat.kind != 'directory' or stat.nlink < 1
                or (private and stat.mode != 0o700)):
            self._fail('parent identity')

    def _node(self, value, kind, mode, links=None):
        if (type(value) is not NodeStat or type(value.identity) is not FileIdentity
                or type(value.identity.device) is not int or value.identity.device < 0
                or type(value.identity.inode) is not int or value.identity.inode <= 0
                or type(value.uid) is not int or value.uid != 503
                or value.kind != kind or type(value.mode) is not int or value.mode != mode
                or type(value.nlink) is not int
                or (links is not None and value.nlink != links)
                or (links is None and value.nlink < 1)):
            self._fail('node shape')
        return value

    def _same(self, left, right):
        if left != right:
            self._fail('name descriptor mismatch')

    def _bound(self, lock):
        self._guard()
        if self.lock is None or lock is not self.lock:
            self._fail('different original binding')

    def acquire(self, packet, nonce, wrapper):
        self._guard()
        if self.attempted:
            self._fail('repeated acquisition')
        if not _hex(packet, 64) or not _hex(nonce, 32) or wrapper != self.wrapper:
            self.refusal = AcquisitionRefused('acquisition pins before mkdir')
            raise self.refusal
        self.attempted = True
        try:
            self._parent(self.workspace)
            try:
                self.fs.mkdir(self.workspace.handle, LOCK_NAME, 0o755)
            except OSError as exc:
                if exc.errno == errno.EEXIST:
                    return None
                raise
            first = self._node(self.fs.stat(self.workspace.handle, LOCK_NAME,
                                            nofollow=True), 'directory', 0o755)
            directory = self.fs.open(self.workspace.handle, LOCK_NAME, kind='directory',
                                     nofollow=True, cloexec=True, exclusive=False, mode=None)
            self.directory_handle = directory
            self._same(first, self.fs.fstat(directory))
            self._same(first, self.fs.stat(self.workspace.handle, LOCK_NAME, nofollow=True))
            if tuple(self.fs.listdir(directory)):
                self._fail('fresh directory inventory')
            timestamp = self.timestamp()
            if (type(timestamp) is not str or re.fullmatch(
                    r'\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z', timestamp) is None):
                self._fail('timestamp')
            datetime.strptime(timestamp, '%Y-%m-%dT%H:%M:%SZ')
            data = f'{self.label} {timestamp} pid={wrapper.pid}\n'.encode('ascii')
            holder = self.fs.open(directory, HOLDER_NAME, kind='regular', nofollow=True,
                                  cloexec=True, exclusive=True, mode=0o644)
            self.holder_handle = holder
            original = self._node(self.fs.fstat(holder), 'regular', 0o644, 1)
            if self.fs.write(holder, data) != len(data):
                self._fail('holder short write')
            binding = LaneBinding(packet, nonce, wrapper, first.identity, original.identity, data)
            self.lock = BoundLock(binding, self.workspace.handle, directory)
            self.verify_lock(self.lock)
            return self.lock
        except BaseException as exc:
            if not isinstance(exc, Exception):
                self._interrupted(exc, 'acquire')
                raise
            self._fail(f'acquisition retained: {exc}')

    def _directory(self, lock):
        self._parent(self.workspace)
        stat = self._node(self.fs.fstat(lock.lock_handle), 'directory', 0o755)
        if stat.identity != lock.binding.lock:
            self._fail('original directory changed')
        self._same(stat, self.fs.stat(self.workspace.handle, LOCK_NAME, nofollow=True))

    def verify_lock(self, lock):
        self._bound(lock)
        try:
            self._directory(lock)
            holder = self._node(self.fs.fstat(self.holder_handle), 'regular', 0o644, 1)
            if holder.identity != lock.binding.holder:
                self._fail('original holder changed')
            self._same(holder, self.fs.stat(lock.lock_handle, HOLDER_NAME, nofollow=True))
            if (self.fs.read(self.holder_handle, len(lock.binding.holder_bytes) + 1)
                    != lock.binding.holder_bytes
                    or tuple(self.fs.listdir(lock.lock_handle)) != (HOLDER_NAME,)):
                self._fail('holder bytes or inventory')
            self._directory(lock)
            self._same(holder, self.fs.stat(lock.lock_handle, HOLDER_NAME, nofollow=True))
            return True
        except BaseException as exc:
            if not isinstance(exc, Exception):
                self._interrupted(exc, 'verify_lock')
                raise
            self._fail(f'lock retained: {exc}')

    def persist_audit(self, audit):
        self._guard()
        if self.audit_attempted:
            self._fail('repeated audit')
        self.audit_attempted = True
        try:
            if (type(audit) is not WrapperAudit or self.lock is None
                    or audit.binding != self.lock.binding
                    or not _positive(audit.proof, self.lock, audit.child_wait)):
                self._fail('audit proof')
            self.verify_lock(self.lock)
            self._parent(self.private, True)
            name = f'held-writer-lane-{self.lock.binding.nonce}.json'
            data = (json.dumps(asdict(audit), default=_json_value,
                               sort_keys=True, separators=(',', ':')) + '\n').encode('ascii')
            if len(data) > 65536:
                self._fail('audit bound')
            fd = self.fs.open(self.private.handle, name, kind='regular', nofollow=True,
                              cloexec=True, exclusive=True, mode=0o600)
            self.audit_handle = fd
            original = self._node(self.fs.fstat(fd), 'regular', 0o600, 1)
            self._same(original, self.fs.stat(self.private.handle, name, nofollow=True))
            if self.fs.write(fd, data) != len(data):
                self._fail('audit short write')
            if self.fs.read(fd, len(data) + 1) != data:
                self._fail('audit bytes')
            self.fs.fsync(fd)
            self._parent(self.private, True)
            self.fs.fsync(self.private.handle)
            self._same(original, self.fs.fstat(fd))
            self._same(original, self.fs.stat(self.private.handle, name, nofollow=True))
            self._parent(self.private, True)
            self.fs.close(fd)
            self.audit_closed = True
            self.audited = True
            return True
        except BaseException as exc:
            if not isinstance(exc, Exception):
                self._interrupted(exc, 'persist_audit')
                raise
            self._fail(f'audit retained: {exc}')

    def unlink_holder(self, lock):
        self._bound(lock)
        if not self.audited or self.unlink_attempted:
            self._fail('unlink order')
        self.verify_lock(lock)
        self.unlink_attempted = True
        try:
            self.fs.unlink(lock.lock_handle, HOLDER_NAME)
            stat = self._node(self.fs.fstat(self.holder_handle), 'regular', 0o644, 0)
            if stat.identity != lock.binding.holder:
                self._fail('unlinked original holder identity', True)
            self._directory(lock)
            if tuple(self.fs.listdir(lock.lock_handle)):
                self._fail('post-unlink inventory', True)
            self.unlinked = True
            return True
        except BaseException as exc:
            if not isinstance(exc, Exception):
                self._interrupted(exc, 'unlink_holder')
                raise
            self.refusal = RemovalUncertain(f'holder removal uncertain: {exc}')
            raise self.refusal from exc

    def remove_directory(self, lock):
        self._bound(lock)
        if not self.unlinked or self.rmdir_attempted:
            self._fail('rmdir order')
        try:
            self._directory(lock)
            if tuple(self.fs.listdir(lock.lock_handle)):
                self._fail('pre-rmdir inventory')
            self.rmdir_attempted = True
            self.fs.rmdir(self.workspace.handle, LOCK_NAME)
            stat = self._node(self.fs.fstat(lock.lock_handle), 'directory', 0o755, 0)
            if stat.identity != lock.binding.lock:
                self._fail('removed original directory identity', True)
            self._parent(self.workspace)
            self.post_rmdir_state = 'ambiguous'
            try:
                current = self.fs.stat(self.workspace.handle, LOCK_NAME, nofollow=True)
            except OSError as exc:
                if exc.errno != errno.ENOENT:
                    raise
                self.post_rmdir_state = 'absent'
            else:
                self.post_rmdir_stat = current
                self.post_rmdir_state = ('original-present' if type(current) is NodeStat
                                         and current.identity == lock.binding.lock
                                         else 'replaced' if type(current) is NodeStat
                                         else 'ambiguous')
                self._fail('post-rmdir name not absent', True)
            self._parent(self.workspace)
            self.removed = True
            return True
        except BaseException as exc:
            if not isinstance(exc, Exception):
                self._interrupted(exc, 'remove_directory')
                raise
            if self.rmdir_attempted:
                self.refusal = RemovalUncertain(f'directory removal uncertain: {exc}')
                raise self.refusal from exc
            self._fail(f'directory retained: {exc}')
