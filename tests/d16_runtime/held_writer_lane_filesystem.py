"""Mandatory injected native-shaped descriptor facade; no operating-system defaults."""
from dataclasses import dataclass
import stat as file_stat

from .held_writer_lane import FileIdentity
from .held_writer_native_lane import NodeStat, ParentBinding


@dataclass(frozen=True)
class NativeFileFlags:
    RDONLY: int
    RDWR: int
    CREAT: int
    EXCL: int
    DIRECTORY: int
    NOFOLLOW: int
    CLOEXEC: int
    NONBLOCK: int
    REMOVEDIR: int


def _integer(value, minimum=0):
    if type(value) is not int or value < minimum:
        raise ValueError('invalid native integer')
    return value


def node_stat(raw):
    """Retain observed links, including zero on removed original descriptors."""
    mode = _integer(raw.st_mode)
    kinds = ((file_stat.S_ISREG, 'regular'), (file_stat.S_ISDIR, 'directory'),
             (file_stat.S_ISLNK, 'symlink'), (file_stat.S_ISFIFO, 'fifo'),
             (file_stat.S_ISSOCK, 'socket'), (file_stat.S_ISCHR, 'character'),
             (file_stat.S_ISBLK, 'block'))
    kind = next((name for predicate, name in kinds if predicate(mode)), 'unknown')
    return NodeStat(FileIdentity(_integer(raw.st_dev), _integer(raw.st_ino, 1)),
                    _integer(raw.st_uid), file_stat.S_IMODE(mode), kind,
                    _integer(raw.st_nlink))


class LaneFilesystem:
    """Implement NativeLanePorts.fs with explicitly supplied native operations.

    listdir_owned consumes and closes its supplied descriptor even when it raises.
    All other descriptor ownership stays with this adapter's caller. openat takes
    a mode of None when no creation is requested. No operation retries errors.
    """

    def __init__(self, native, flags, *, mask_pin):
        if type(mask_pin) is not int or mask_pin != 0o022:
            raise ValueError('mask pin must be 022')
        if type(flags) is not NativeFileFlags:
            raise ValueError('mandatory native flags')
        for name, value in vars(flags).items():
            _integer(value)
            if name != 'RDONLY' and value == 0:
                raise ValueError('missing native flag')
        if flags.RDONLY == flags.RDWR:
            raise ValueError('distinct access modes required')
        values = [value for name, value in vars(flags).items()
                  if name not in ('RDONLY', 'REMOVEDIR')]
        if any(left & right for index, left in enumerate(values)
               for right in values[index + 1:]):
            raise ValueError('overlapping native open flags')
        if any(flags.RDONLY & value for value in values):
            raise ValueError('overlapping read-only access mode')
        for name in ('open', 'openat', 'fstatat', 'fstat', 'pread', 'write',
                     'mkdirat', 'unlinkat', 'listdir_owned', 'fsync', 'close'):
            if not callable(getattr(native, name, None)):
                raise ValueError('missing native operation: ' + name)
        self.native, self.flags = native, flags

    def _directory_flags(self):
        f = self.flags
        return f.RDONLY | f.DIRECTORY | f.NOFOLLOW | f.CLOEXEC

    @staticmethod
    def _name(name):
        if (type(name) is not str or not name or name in ('.', '..')
                or '/' in name or '\x00' in name):
            raise ValueError('invalid relative name')
        return name

    def stat(self, parent, name, *, nofollow):
        if nofollow is not True:
            raise ValueError('nofollow required')
        return node_stat(self.native.fstatat(parent, self._name(name),
                                            follow_symlinks=False))

    def fstat(self, handle):
        return node_stat(self.native.fstat(handle))

    def open(self, parent, name, *, kind, nofollow, cloexec, exclusive, mode):
        if nofollow is not True or cloexec is not True:
            raise ValueError('descriptor guards required')
        f = self.flags
        if kind == 'directory' and exclusive is False and mode is None:
            flags = self._directory_flags()
        elif (kind == 'regular' and exclusive is True and type(mode) is int
              and mode in (0o600, 0o644)):
            flags = f.RDWR | f.CREAT | f.EXCL | f.NOFOLLOW | f.CLOEXEC | f.NONBLOCK
        else:
            raise ValueError('unsupported open role')
        return self.native.openat(parent, self._name(name), flags, mode)

    def mkdir(self, parent, name, mode):
        if type(mode) is not int or mode not in (0o700, 0o755):
            raise ValueError('unsupported directory mode')
        return self.native.mkdirat(parent, self._name(name), mode)

    def unlink(self, parent, name):
        return self.native.unlinkat(parent, self._name(name), 0)

    def rmdir(self, parent, name):
        return self.native.unlinkat(parent, self._name(name), self.flags.REMOVEDIR)

    def write(self, handle, data):
        if type(data) is not bytes:
            raise ValueError('bytes required')
        return self.native.write(handle, data)

    def fsync(self, handle):
        return self.native.fsync(handle)

    def close(self, handle):
        return self.native.close(handle)

    def listdir(self, handle):
        original = self.fstat(handle)
        original_pin = self._directory_pin(original)
        # dup shares directory position. A fresh open description preserves both
        # the original cursor and complete repeated inventories.
        owned = self.native.openat(handle, '.', self._directory_flags(), None)
        try:
            current = self.fstat(owned)
            if (self._directory_pin(current) != original_pin
                    or self._directory_pin(self.fstat(handle)) != original_pin):
                raise ValueError('inventory directory changed')
        except BaseException as original_error:
            self._close_after_failure([owned], original_error)
        # Ownership transfers even on failure; never close or rewind the original.
        names = self.native.listdir_owned(owned)
        return tuple(self._name(name) for name in names if name not in ('.', '..'))

    @staticmethod
    def _read_pin(raw):
        value = node_stat(raw)
        if value.kind != 'regular':
            raise ValueError('positional read requires regular descriptor')
        return value, _integer(raw.st_size)

    def read(self, handle, limit):
        _integer(limit)
        before = self._read_pin(self.native.fstat(handle))
        chunks, offset = [], 0
        while offset < limit:
            count = min(65536, limit - offset)
            chunk = self.native.pread(handle, count, offset)
            if type(chunk) is not bytes or len(chunk) > count:
                raise ValueError('invalid positional read result')
            if not chunk:
                if offset < min(before[1], limit):
                    raise ValueError('premature positional EOF')
                break
            chunks.append(chunk)
            offset += len(chunk)
        if self._read_pin(self.native.fstat(handle)) != before:
            raise ValueError('descriptor changed during read')
        return b''.join(chunks)

    def _close_all(self, handles):
        failure = None
        later = None
        for handle in reversed(handles):
            try:
                self.native.close(handle)
            except BaseException as exc:
                if failure is None:
                    failure = exc
                else:
                    later = exc
        if failure is not None:
            if later is not None:
                raise failure from later
            raise failure

    def _close_after_failure(self, handles, original_error):
        try:
            self._close_all(handles)
        except BaseException as close_error:
            raise original_error from close_error
        raise original_error

    @staticmethod
    def _directory_pin(value):
        if value.kind != 'directory' or value.nlink < 1:
            raise ValueError('linked directory required')
        return value.identity, value.kind, value.mode, value.uid

    def _walk(self, path):
        if (type(path) is not str or not path.startswith('/') or '\x00' in path
                or (path != '/' and any(part in ('', '.', '..')
                                        for part in path[1:].split('/')))):
            raise ValueError('canonical absolute directory required')
        handles = []
        try:
            handles.append(self.native.open('/', self._directory_flags()))
            self._directory_pin(self.fstat(handles[-1]))
            for name in (() if path == '/' else path[1:].split('/')):
                first = self.stat(handles[-1], name, nofollow=True)
                pin = self._directory_pin(first)
                parent = handles[-1]
                handles.append(self.open(parent, name, kind='directory', nofollow=True,
                                         cloexec=True, exclusive=False, mode=None))
                if (self._directory_pin(self.fstat(handles[-1])) != pin
                        or self._directory_pin(self.stat(parent, name, nofollow=True)) != pin):
                    raise ValueError('directory component changed')
            return handles, self.fstat(handles[-1])
        except BaseException as original_error:
            self._close_after_failure(handles, original_error)

    def bind_parent(self, canonical_path):
        handles, original = self._walk(canonical_path)
        final = handles[-1]
        try:
            self._close_all(handles[:-1])
        except BaseException as original_error:
            self._close_after_failure([final], original_error)

        def verify():
            temporary, current = self._walk(canonical_path)
            try:
                if (self._directory_pin(current) != self._directory_pin(original)
                        or self._directory_pin(self.fstat(final))
                        != self._directory_pin(original)):
                    raise ValueError('canonical parent replaced')
            except BaseException as original_error:
                self._close_after_failure(temporary, original_error)
            self._close_all(temporary)
            return True

        return ParentBinding(final, original.identity, verify)
