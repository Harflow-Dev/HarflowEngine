"""Independent injected session holder reader; no native defaults or selector."""
import stat
from dataclasses import dataclass

from .held_writer_lane import FileIdentity
from .held_writer_lane_filesystem import LaneFilesystem, _integer
from .held_writer_native_lane import HOLDER_NAME, LOCK_NAME
from .held_writer_owner_session import (
    FileEvidence, InnerInput, LockEvidence, OwnerSample, _lane_input, _lock,
)

COMMON_PARENT = '/Users/Shared/Code/Harflow/.claude-work'


def file_evidence(raw):
    """Session evidence retains the complete observed mode, unlike NodeStat."""
    return FileEvidence(_integer(raw.st_dev), _integer(raw.st_ino, 1),
                        _integer(raw.st_mode), _integer(raw.st_uid),
                        _integer(raw.st_nlink))


def _check_file(value, kind, mode, identity, links=None):
    if (not kind(value.mode) or stat.S_IMODE(value.mode) != mode
            or value.uid != 503 or value.links < 1
            or (links is not None and value.links != links)
            or (value.device, value.inode) != (identity.device, identity.inode)):
        raise ValueError('reopened file identity or metadata mismatch')
    return value


@dataclass(frozen=True)
class ReopenFailure:
    """Retain exact exceptions, including their preexisting cause/context chains.

    primary is the observation error, or the first close error if observation
    succeeded. close_errors retains every final cleanup error in observed order,
    including later interruptions. This record never supplies positive evidence.
    """
    primary: BaseException
    observation_error: BaseException | None
    close_errors: tuple[BaseException, ...]


class SessionReopener:
    """Own only newly reopened handles, independently of inherited lane handles.

    The mandatory facade and flags have LaneFilesystem's injected contract.
    No creation, mutation, cursor adjustment or system fallback is provided.
    """

    def __init__(self, native, flags, *, canonical_parent, mask_pin):
        if canonical_parent != COMMON_PARENT or type(canonical_parent) is not str:
            raise ValueError('fixed common parent required')
        self.fs = LaneFilesystem(native, flags, mask_pin=mask_pin)
        self.native, self.flags = native, flags
        self.last_failure: ReopenFailure | None = None

    @staticmethod
    def _input(expected):
        if (type(expected) is not InnerInput
                or type(expected.outer) is not OwnerSample
                or type(expected.lock_mode) is not int or expected.lock_mode != 0o755
                or type(expected.holder_mode) is not int or expected.holder_mode != 0o644):
            raise ValueError('strict session input required')
        _lane_input(expected, expected.outer.identity)
        lane = expected.lane
        if (type(expected.registered_boot) is not str or not expected.registered_boot
                or expected.registered_boot != expected.outer.identity.boot
                or expected.registered_boot != lane.wrapper.boot):
            raise ValueError('registered session boot mismatch')
        for identity in (lane.lock, lane.holder):
            if type(identity) is not FileIdentity:
                raise ValueError('exact file identity required')
            _integer(identity.device)
            _integer(identity.inode, 1)
        if type(lane.holder_bytes) is not bytes or not 0 < len(lane.holder_bytes) <= 4096:
            raise ValueError('bounded expected holder bytes required')

    def _named(self, parent, name):
        return file_evidence(self.native.fstatat(parent, name, follow_symlinks=False))

    def _opened(self, handle):
        return file_evidence(self.native.fstat(handle))

    @staticmethod
    def _same(first, *others):
        if any(current != first for current in others):
            raise ValueError('reopened name or original descriptor changed')

    def _read(self, holder, evidence, expected):
        before = self.native.fstat(holder)
        self._same(evidence, file_evidence(before))
        if _integer(before.st_size) != len(expected):
            raise ValueError('holder size mismatch')
        chunks, offset, cap, eof = [], 0, len(expected) + 1, False
        while offset < cap:
            count = min(65536, cap - offset)
            chunk = self.native.pread(holder, count, offset)
            if type(chunk) is not bytes or len(chunk) > count:
                raise ValueError('invalid positional read result')
            if not chunk:
                eof = True
                break
            chunks.append(chunk)
            offset += len(chunk)
        after = self.native.fstat(holder)
        self._same(evidence, file_evidence(after))
        data = b''.join(chunks)
        if not eof or data != expected or _integer(after.st_size) != len(expected):
            raise ValueError('holder bytes, EOF or size mismatch')
        return data

    def _observe(self, expected, handles, parent):
        lane = expected.lane
        lock = _check_file(self._named(parent, LOCK_NAME), stat.S_ISDIR,
                           0o755, lane.lock)
        directory = self.native.openat(parent, LOCK_NAME, self.fs._directory_flags(), None)
        handles.append(directory)
        self._same(lock, self._opened(directory), self._named(parent, LOCK_NAME))
        holder = _check_file(self._named(directory, HOLDER_NAME), stat.S_ISREG,
                             0o644, lane.holder, 1)
        flags = self.flags.RDONLY | self.flags.NOFOLLOW | self.flags.CLOEXEC | self.flags.NONBLOCK
        handle = self.native.openat(directory, HOLDER_NAME, flags, None)
        handles.append(handle)
        self._same(holder, self._opened(handle), self._named(directory, HOLDER_NAME))
        data = self._read(handle, holder, lane.holder_bytes)
        self._same(holder, self._opened(handle), self._named(directory, HOLDER_NAME))
        self._same(lock, self._opened(directory), self._named(parent, LOCK_NAME))
        value = LockEvidence(lock, holder, data, True)
        _lock(value, expected, expected.outer.identity)
        return value

    @staticmethod
    def _same_parent(first, *others):
        def pin(value):
            if not stat.S_ISDIR(value.mode) or value.links < 1:
                raise ValueError('linked workspace parent required')
            return value.device, value.inode, value.mode, value.uid
        original = pin(first)
        if any(pin(current) != original for current in others):
            raise ValueError('workspace parent changed')

    def _close(self, handles, original):
        errors = []
        for handle in reversed(handles):
            try:
                self.native.close(handle)
            except BaseException as exc:
                errors.append(exc)
        primary = original if original is not None else (errors[0] if errors else None)
        if primary is not None:
            self.last_failure = ReopenFailure(primary, original, tuple(errors))
            # Keep the exact first failure and its existing cause chain intact.
            # Later interruptions and all cleanup errors remain in last_failure.
            raise primary

    def reopened_lock(self, expected: InnerInput) -> LockEvidence:
        self.last_failure = None
        handles, original, result = [], None, None
        try:
            self._input(expected)
            walked, _ = self.fs._walk(COMMON_PARENT)
            handles.extend(walked)
            parent = handles[-1]
            parent_before = self._opened(parent)
            result = self._observe(expected, handles, parent)
            self._same_parent(parent_before, self._opened(parent))
            temporary, _ = self.fs._walk(COMMON_PARENT)
            handles.extend(temporary)
            self._same_parent(parent_before, self._opened(temporary[-1]), self._opened(parent))
        except BaseException as exc:
            original = exc
        self._close(handles, original)
        return result
