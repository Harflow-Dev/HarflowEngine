"""Injected private artifact I/O; no filesystem or semantic authority defaults."""
from dataclasses import dataclass
import hashlib
import os
from types import MappingProxyType

from .held_writer_committed_layout import layout
from .held_writer_owner_handoff import Handoff
from .held_writer_evidence_commitment import EvidenceReference, MARKER_SIZE
from .held_writer_private_claim_verify import directory, identity, named, regular, require, stable


@dataclass(frozen=True)
class Namespace:
    scope: str
    fd: int
    identity: tuple


@dataclass(frozen=True)
class ArtifactReceipt:
    role: str
    scope: str
    leaf: str
    raw: bytes
    reference: EvidenceReference


def _summary(value):
    if type(value) is bytes:
        return dict(size=len(value), sha256=hashlib.sha256(value).hexdigest())
    return value


@dataclass(frozen=True)
class Acquisition:
    sequence: int
    fd: int


class _ObservedFilesystem:
    def __init__(self, owner):
        self.owner = owner

    def __getattr__(self, name):
        def invoke(*args, **kwargs):
            owner = self.owner
            require(len(owner.attempts) < 100000, 'bounded operation history')
            record = dict(operation=name, args=tuple(_summary(a) for a in args),
                          kwargs=kwargs, returned=False)
            owner.attempts.append(record)

            def observed():
                result = getattr(owner.filesystem, name)(*args, **kwargs)
                record.update(returned=True, result=_summary(result))
                if name == 'open':
                    owner.handles.append(result)
                    record['acquisition'] = len(owner.handles)
                    owner.acquisitions.append(Acquisition(len(owner.handles), result))
                    require(type(result) is int and result >= 0
                            and result not in owner.outstanding
                            and result not in {n.fd for n in owner.namespaces.values()},
                            'new outstanding file descriptor')
                    owner.outstanding.add(result)
                elif name == 'close' and result is None:
                    owner.closed.append(args[0])
                    owner.outstanding.discard(args[0])
                return result

            try:
                return owner.guard.call(observed)
            except BaseException as exc:
                if owner.refusal is None:
                    owner.refusal = exc
                raise
        return invoke


class ArtifactIO:
    """One-use roles, explicit retained directories, no retry or failure cleanup.

    The injected filesystem must implement descriptor-relative open/stat, path_stat,
    fstat, pread, write, fsync and close. Caller retains uncertain acquired handles.
    Namespace handles must already be independently acquired by the caller.
    """
    def __init__(self, binding, namespaces, *, filesystem, guard):
        require(type(guard) is Handoff and guard.context.binding is binding,
                'exact transaction interruption guard and binding')
        self.binding, self.filesystem, self.guard = binding, filesystem, guard
        self.attempts, self.handles, self.closed = [], [], []
        self.outstanding = set()
        self.acquisitions = []
        self.refusal = None
        self.marker_used = False
        self.fs = _ObservedFilesystem(self)
        self.specs = {s.role: s for s in layout(binding)}
        require(type(namespaces) is tuple and all(type(n) is Namespace for n in namespaces),
                'exact admitted namespaces')
        self.namespaces = MappingProxyType({n.scope: n for n in namespaces})
        require(len(self.namespaces) == len(namespaces) and 'parent' in self.namespaces
                and set(self.namespaces) <= {'parent', 'case', 'recorder'},
                'distinct namespaces')
        require(self.namespaces['parent'].identity == binding.parent_identity,
                'original parent pin')
        require(len({n.fd for n in namespaces}) == len(namespaces), 'distinct descriptors')
        require(len({n.identity[:2] for n in namespaces}) == len(namespaces),
                'distinct namespace identities')
        self.used, self.identities = set(), set()
        self.observations = []
        self._bookends()

    def _bookends(self):
        b, fs, ns = self.binding, self.fs, self.namespaces
        for n in ns.values():
            require(type(n.fd) is int and n.fd >= 0, 'owned directory descriptor')
            directory(fs, n.fd, n.identity)
        parent = ns['parent']
        require(identity(fs.path_stat(b.parent_path)) == parent.identity, 'named parent')
        for scope, leaf in (('case', b.case_name), ('recorder', b.recorder_name)):
            if scope in ns:
                require(identity(named(fs, parent.fd, leaf, ns[scope].fd,
                                       self.observations)) == ns[scope].identity,
                        'named private namespace')

    def _select(self, role):
        require(self.refusal is None, 'transaction already interrupted')
        require(role in self.specs and role not in self.used, 'unused fixed role')
        self.used.add(role)
        spec = self.specs[role]
        require(spec.scope in self.namespaces, 'independently opened namespace')
        self._bookends()
        return spec, self.namespaces[spec.scope].fd

    def _open(self, spec, parent, flags):
        fd = self.fs.open(spec.leaf, flags | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_CLOEXEC,
                          0o600, dir_fd=parent)
        require(type(fd) is int and fd >= 0 and fd in self.outstanding
                and fd not in {n.fd for n in self.namespaces.values()}, 'new owned file')
        return fd

    def _read(self, spec, parent, fd):
        fs = self.fs
        before = regular(fs, fd, 0o600)
        require(type(before.st_size) is int and 0 < before.st_size <= spec.cap,
                'bounded artifact size')
        require(before.st_dev > 0 and before.st_ino > 0, 'positive artifact identity')
        raw = bytearray()
        for _ in range(8192):
            if len(raw) == before.st_size:
                break
            count = min(65536, before.st_size - len(raw))
            chunk = fs.pread(fd, count, len(raw))
            require(type(chunk) is bytes and 0 < len(chunk) <= count,
                    'exact bounded positional read')
            raw.extend(chunk)
        require(len(raw) == before.st_size, 'bounded positional read count')
        eof = fs.pread(fd, 1, len(raw))
        require(type(eof) is bytes and eof == b'', 'actual positional read-zero EOF')
        raw = bytes(raw)
        require(stable(named(fs, parent, spec.leaf, fd, self.observations)) == stable(before),
                'stable named artifact')
        key = (before.st_dev, before.st_ino)
        require(key not in self.identities, 'distinct artifact identity')
        self.identities.add(key)
        self.last_metadata = stable(before)
        return ArtifactReceipt(spec.role, spec.scope, spec.leaf, raw, EvidenceReference(
            before.st_dev, before.st_ino, len(raw), hashlib.sha256(raw).hexdigest()))

    def _close(self, fd):
        require(self.fs.close(fd) is None, 'positive original close')

    def _read_public(self, role):
        spec, parent = self._select(role)
        fd = self._open(spec, parent, os.O_RDONLY)
        receipt = self._read(spec, parent, fd)
        self._bookends()
        metadata = self.last_metadata
        self._close(fd)
        self._closed_name(spec, parent, metadata)
        self._bookends()
        return receipt

    def _publish_public(self, role, raw):
        spec, parent = self._select(role)
        require(not spec.existing and type(raw) is bytes and 0 < len(raw) <= spec.cap,
                'new bounded artifact')
        fd = self._open(spec, parent, os.O_RDWR | os.O_CREAT | os.O_EXCL)
        require(regular(self.fs, fd, 0o600).st_size == 0, 'fresh empty artifact')
        written = self.fs.write(fd, raw)
        require(type(written) is int and written == len(raw), 'one exact complete write')
        require(self.fs.fsync(fd) is None, 'positive artifact sync')
        receipt = self._read(spec, parent, fd)
        require(receipt.raw == raw, 'exact artifact readback')
        self._bookends()
        metadata = self.last_metadata
        self._close(fd)
        self._closed_name(spec, parent, metadata)
        require(self.fs.fsync(parent) is None, 'positive namespace sync')
        self._bookends()
        return receipt

    def _closed_name(self, spec, parent, metadata):
        value = self.fs.stat(spec.leaf, dir_fd=parent, follow_symlinks=False)
        require(stable(value) == metadata, 'stable named artifact after close')

    def checked(self, operation, *args):
        require(self.refusal is None, 'transaction already refused')
        try:
            return self.guard.call(operation, *args)
        except BaseException as exc:
            if self.refusal is None:
                self.refusal = exc
            raise

    def read(self, role):
        return self.checked(self._read_public, role)

    def publish(self, role, raw):
        return self.checked(self._publish_public, role, raw)

    def emit_marker(self, callback, raw):
        def emit():
            require(not self.marker_used, 'single original marker emission')
            self.marker_used = True
            require(type(raw) is bytes and len(raw) == MARKER_SIZE, 'exact marker bytes')
            record = dict(operation='marker', raw=raw, returned=False)
            self.attempts.append(record)
            written = callback(raw)
            record.update(returned=True, result=written)
            require(type(written) is int and written == len(raw), 'exact marker write')
            return written
        return self.checked(emit)
