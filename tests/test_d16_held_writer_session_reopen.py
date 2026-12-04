"""Fake-only tests for independent held-writer session lock reopening."""

import errno
import stat
import unittest
from dataclasses import dataclass, replace

from d16_runtime.held_writer_lane import FileIdentity, LaneBinding, ProcessIdentity
from d16_runtime.held_writer_lane_filesystem import NativeFileFlags
from d16_runtime.held_writer_owner_session import (
    FileEvidence, InnerInput, KernelIdentity, LockEvidence, OwnerSample, Terminal,
)
from d16_runtime.held_writer_session_reopen import COMMON_PARENT, SessionReopener


@dataclass(frozen=True)
class RawStat:
    st_dev: int
    st_ino: int
    st_uid: int
    st_mode: int
    st_nlink: int
    st_size: int


def directory(inode, mode=0o755, links=2):
    return RawStat(1, inode, 503, stat.S_IFDIR | mode, links, 0)


def regular(inode, mode=0o644, links=1, size=0):
    return RawStat(1, inode, 503, stat.S_IFREG | mode, links, size)


FLAGS = NativeFileFlags(
    RDONLY=1, RDWR=2, CREAT=4, EXCL=8, DIRECTORY=16,
    NOFOLLOW=32, CLOEXEC=64, NONBLOCK=128, REMOVEDIR=256,
)


class FakeNative:
    def __init__(self, *, holder_bytes=b"writer 2026-12-04T12:00:00Z pid=700\n"):
        self.calls = []
        self.next_fd = 100
        self.fd_paths = {}
        self.fd_stats = {}
        self.path_stats = {"/": directory(1)}
        self.stat_sequences = {}
        self.fstat_sequences = {}
        self.fstat_path_sequences = {}
        self.holder_bytes = holder_bytes
        self.contents = {}
        self.pread_chunk = None
        self.pread_override = None
        self.on_pread = None
        self.close_errors = []
        self.closed = []
        self.parents = ["/Users", "/Users/Shared", "/Users/Shared/Code",
                        "/Users/Shared/Code/Harflow", COMMON_PARENT]
        for index, path in enumerate(self.parents, start=2):
            self.path_stats[path] = directory(index)
        self.path_stats[COMMON_PARENT + "/build-lane.lock"] = directory(20, 0o755)
        self.path_stats[COMMON_PARENT + "/build-lane.lock/holder"] = regular(
            21, 0o644, 1, len(holder_bytes))
        self.contents[COMMON_PARENT + "/build-lane.lock/holder"] = holder_bytes

    def _fd(self, path, raw):
        fd = self.next_fd
        self.next_fd += 1
        self.fd_paths[fd] = path
        self.fd_stats[fd] = raw
        if path in self.fstat_path_sequences:
            self.fstat_sequences[fd] = self.fstat_path_sequences.pop(path)
        self.calls.append(("fd", fd, path))
        return fd

    def open(self, path, flags):
        self.calls.append(("open", path, flags))
        return self._fd(path, self.path_stats[path])

    def openat(self, parent, name, flags, mode):
        path = self.fd_paths[parent].rstrip("/") + "/" + name
        self.calls.append(("openat", parent, name, flags, mode))
        return self._fd(path, self.path_stats[path])

    def fstatat(self, parent, name, *, follow_symlinks):
        path = self.fd_paths[parent].rstrip("/") + "/" + name
        self.calls.append(("fstatat", parent, name, follow_symlinks))
        sequence = self.stat_sequences.get(path)
        if sequence:
            result = sequence.pop(0)
            if not sequence:
                self.stat_sequences.pop(path, None)
            if isinstance(result, BaseException):
                raise result
            self.path_stats[path] = result
            return result
        if path not in self.path_stats:
            raise OSError(errno.ENOENT, "missing entry")
        return self.path_stats[path]

    def fstat(self, handle):
        self.calls.append(("fstat", handle))
        sequence = self.fstat_sequences.get(handle)
        if sequence:
            result = sequence.pop(0)
            if not sequence:
                self.fstat_sequences.pop(handle, None)
            if isinstance(result, BaseException):
                raise result
            return result
        return self.fd_stats[handle]

    def pread(self, handle, count, offset):
        self.calls.append(("pread", handle, count, offset))
        if self.on_pread is not None:
            self.on_pread()
        if self.pread_override is not None:
            if isinstance(self.pread_override, BaseException):
                raise self.pread_override
            return self.pread_override
        contents = self.contents[self.fd_paths[handle]]
        size = count if self.pread_chunk is None else min(count, self.pread_chunk)
        return contents[offset:offset + size]

    def write(self, _handle, _data):
        raise AssertionError("session reopen must not write")

    def mkdirat(self, *_args):
        raise AssertionError("session reopen must not create directories")

    def unlinkat(self, *_args):
        raise AssertionError("session reopen must not unlink")

    def listdir_owned(self, *_args):
        raise AssertionError("session reopen must not list directories")

    def fsync(self, *_args):
        raise AssertionError("session reopen must not sync")

    def close(self, handle):
        self.calls.append(("close", handle))
        self.closed.append(handle)
        self.fd_paths.pop(handle, None)
        if self.close_errors:
            error = self.close_errors.pop(0)
            if error is not None:
                raise error


class SessionReopenTests(unittest.TestCase):
    def expected(self, *, holder_bytes=None, lock=None, holder=None, label="writer"):
        pid, boot = 700, "boot-1"
        identity = KernelIdentity(pid, 600, 503, 12, 34, boot)
        outer = OwnerSample(Terminal(99, 700, 600), identity)
        holder_bytes = holder_bytes or f"{label} 2026-12-04T12:00:00Z pid={pid}\n".encode()
        lane = LaneBinding("a" * 64, "b" * 32,
            ProcessIdentity(pid, 503, "12.000034", boot),
            lock or FileIdentity(1, 20), holder or FileIdentity(1, 21), holder_bytes)
        return InnerInput(outer, boot, lane, label, 0o755, 0o644,
                          "a" * 64, "b" * 32)

    def reopener(self, native=None, *, parent=COMMON_PARENT):
        return SessionReopener(native or FakeNative(), FLAGS,
                               canonical_parent=parent, mask_pin=0o022)

    def test_reopens_fixed_parent_lock_and_holder_independently_with_full_evidence(self):
        native = FakeNative()
        expected = self.expected()
        borrowed = native._fd(COMMON_PARENT + "/build-lane.lock", directory(20))
        result = self.reopener(native).reopened_lock(expected)
        self.assertIn(borrowed, native.fd_paths)
        self.assertNotIn(borrowed, native.closed)
        self.assertIs(type(result), LockEvidence)
        self.assertIs(result.no_follow, True)
        self.assertEqual(result.holder_bytes, expected.lane.holder_bytes)
        self.assertEqual(result.lock, FileEvidence(1, 20, stat.S_IFDIR | 0o755, 503, 2))
        self.assertEqual(result.holder,
                         FileEvidence(1, 21, stat.S_IFREG | 0o644, 503, 1))
        names = [call[0] for call in native.calls]
        self.assertEqual(names.count("open"), 2)
        self.assertEqual(names.count("pread"), 2)  # holder bytes then real EOF
        root_opens = [call for call in native.calls if call[0] == "open"]
        self.assertTrue(all(call == ("open", "/", FLAGS.RDONLY | FLAGS.DIRECTORY |
                                      FLAGS.NOFOLLOW | FLAGS.CLOEXEC)
                            for call in root_opens))
        self.assertTrue(all(call[3] is False for call in native.calls if call[0] == "fstatat"))
        opens = [call for call in native.calls if call[0] == "openat"]
        lock_open, holder_open = opens[5:7]
        self.assertEqual(lock_open[2], "build-lane.lock")
        self.assertEqual(lock_open[3], FLAGS.RDONLY | FLAGS.DIRECTORY |
                         FLAGS.NOFOLLOW | FLAGS.CLOEXEC)
        self.assertIsNone(lock_open[4])
        self.assertEqual(holder_open[2], "holder")
        self.assertEqual(holder_open[3], FLAGS.RDONLY | FLAGS.NOFOLLOW |
                         FLAGS.CLOEXEC | FLAGS.NONBLOCK)
        self.assertFalse(holder_open[3] & (FLAGS.CREAT | FLAGS.EXCL))
        self.assertIsNone(holder_open[4])
        opened_handles = [call[1] for call in native.calls
                          if call[0] == "fd" and call[1] != borrowed]
        self.assertEqual(native.closed, list(reversed(opened_handles)))
        self.assertEqual(len(native.closed), len(set(native.closed)))

    def test_fixed_parent_and_expected_input_are_strict_before_descriptor_walk(self):
        native = FakeNative()
        with self.assertRaises(ValueError):
            self.reopener(native, parent="/tmp/other")
        self.assertEqual(native.calls, [])

        for changed in (
            InnerInput(self.expected().outer, "other-boot", self.expected().lane,
                       "writer", 0o755, 0o644, "a" * 64, "b" * 32),
            InnerInput(self.expected().outer, "boot-1", self.expected().lane,
                       "writer", 0o700, 0o644, "a" * 64, "b" * 32),
            InnerInput(self.expected().outer, "boot-1", self.expected().lane,
                       "writer", 0o755, 0o600, "a" * 64, "b" * 32),
        ):
            with self.subTest(changed=changed):
                native = FakeNative()
                with self.assertRaises(ValueError):
                    self.reopener(native).reopened_lock(changed)
                self.assertEqual(native.calls, [])

    def test_holder_read_uses_short_positional_reads_and_must_reach_actual_eof(self):
        expected = self.expected()
        native = FakeNative(holder_bytes=expected.lane.holder_bytes)
        native.pread_chunk = 7
        result = self.reopener(native).reopened_lock(expected)
        self.assertEqual(result.holder_bytes, expected.lane.holder_bytes)
        calls = [c for c in native.calls if c[0] == "pread"]
        self.assertEqual([c[3] for c in calls], list(range(0, len(expected.lane.holder_bytes), 7)) +
                         [len(expected.lane.holder_bytes)])
        self.assertTrue(all(c[2] == min(65536, len(expected.lane.holder_bytes) + 1 - c[3])
                            for c in calls))

        native = FakeNative(holder_bytes=expected.lane.holder_bytes)
        native.contents[COMMON_PARENT + "/build-lane.lock/holder"] = expected.lane.holder_bytes[:-1]
        with self.assertRaises(ValueError):
            self.reopener(native).reopened_lock(expected)
        self.assertTrue(native.closed)

    def test_holder_metadata_pid_bytes_and_path_bookends_refuse(self):
        expected = self.expected()
        cases = (
            ("/build-lane.lock", directory(20, 0o700), None),
            ("/build-lane.lock", directory(20, 0o755, links=0), None),
            ("/build-lane.lock/holder", regular(21, 0o600), None),
            ("/build-lane.lock/holder", regular(21, 0o644, links=2), None),
            ("/build-lane.lock/holder", RawStat(1, 21, 503, stat.S_IFDIR | 0o755, 2, 0), None),
            ("/build-lane.lock/holder", RawStat(1, 21, 503, stat.S_IFLNK | 0o777, 1, 0), None),
            ("/build-lane.lock/holder", RawStat(1, 21, 503, stat.S_IFIFO | 0o600, 1, 0), None),
            ("/build-lane.lock/holder", regular(21, 0o644),
             b"writer 2026-12-04T12:00:00Z pid=701\n"),
        )
        for suffix, raw, bytes_override in cases:
            with self.subTest(suffix=suffix, raw=raw, bytes_override=bytes_override):
                native = FakeNative()
                path = COMMON_PARENT + suffix
                if bytes_override is None:
                    native.path_stats[path] = raw
                    if suffix.endswith("holder"):
                        native.contents[path] = expected.lane.holder_bytes
                else:
                    native.contents[path] = bytes_override
                    native.path_stats[path] = regular(21, 0o644, 1, len(bytes_override))
                with self.assertRaises(ValueError):
                    self.reopener(native).reopened_lock(expected)
                self.assertTrue(native.closed)
                if suffix.endswith("holder") and bytes_override is None:
                    self.assertNotIn("pread", [call[0] for call in native.calls])
                    self.assertFalse(any(call[0] == "openat" and call[2] == "holder"
                                         for call in native.calls))

        native = FakeNative()
        lock_path = COMMON_PARENT + "/build-lane.lock"
        native.stat_sequences[lock_path] = [directory(20), directory(22)]
        with self.assertRaises(ValueError):
            self.reopener(native).reopened_lock(expected)
        self.assertTrue(native.closed)

        native = FakeNative()
        holder_path = lock_path + "/holder"
        native.stat_sequences[holder_path] = [regular(21), regular(23)]
        with self.assertRaises(ValueError):
            self.reopener(native).reopened_lock(expected)
        self.assertTrue(native.closed)

        native = FakeNative()
        native.fstat_path_sequences[holder_path] = [regular(21), regular(24)]
        with self.assertRaises(ValueError):
            self.reopener(native).reopened_lock(expected)
        self.assertTrue(native.closed)

    def test_first_read_error_and_close_failures_preserve_original_and_close_only_new_handles(self):
        native = FakeNative()
        original_error = OSError(errno.EIO, "holder pread failed")
        close_errors = [OSError(errno.EBADF, "close one"),
                        OSError(errno.EBADF, "close two")]
        native.pread_override = original_error
        native.close_errors = close_errors.copy()
        reader = self.reopener(native)
        with self.assertRaises(OSError) as raised:
            reader.reopened_lock(self.expected())
        self.assertIs(raised.exception, original_error)
        self.assertIs(reader.last_failure.primary, original_error)
        self.assertIs(reader.last_failure.observation_error, original_error)
        self.assertEqual(reader.last_failure.close_errors, tuple(close_errors))
        self.assertTrue(native.closed)
        self.assertEqual(native.closed, list(dict.fromkeys(native.closed)))
        opened_handles = [call[1] for call in native.calls if call[0] == "fd"]
        self.assertEqual(native.closed, list(reversed(opened_handles)))
        self.assertEqual(len(native.closed), 8)
        self.assertEqual([c[0] for c in native.calls].count("pread"), 1)
        self.assertEqual(len([c for c in native.calls if c[0] == "openat"]), 7)

    def test_successful_observation_close_error_is_exact_and_prevents_result(self):
        native = FakeNative()
        first = OSError(errno.EIO, "first close")
        later = OSError(errno.EBADF, "last close")
        native.close_errors = [first, *([None] * 12), later]
        reader = self.reopener(native)
        with self.assertRaises(OSError) as raised:
            reader.reopened_lock(self.expected())
        self.assertIs(raised.exception, first)
        self.assertIs(reader.last_failure.primary, first)
        self.assertIsNone(reader.last_failure.observation_error)
        self.assertEqual(reader.last_failure.close_errors, (first, later))
        opened = [call[1] for call in native.calls if call[0] == "fd"]
        self.assertEqual(native.closed, list(reversed(opened)))
        self.assertEqual(len(native.closed), len(set(native.closed)))
        self.assertEqual([call[0] for call in native.calls].count("pread"), 2)

    def test_second_parent_walk_error_retains_own_cause_and_first_walk_close_error(self):
        native = FakeNative()
        primary = OSError(errno.ESTALE, "second parent walk changed")
        inner_close = OSError(errno.EBADF, "second walk temporary close")
        first_walk_close = OSError(errno.EIO, "first walk holder close")
        native.fstat_sequences[113] = [directory(6), primary]
        native.close_errors = [inner_close, None, None, None, None, None,
                               first_walk_close, None, None, None, None, None, None, None]
        reader = self.reopener(native)
        with self.assertRaises(OSError) as raised:
            reader.reopened_lock(self.expected())
        self.assertIs(raised.exception, primary)
        self.assertIs(primary.__cause__, inner_close)
        self.assertIs(reader.last_failure.primary, primary)
        self.assertIs(reader.last_failure.observation_error, primary)
        self.assertEqual(reader.last_failure.close_errors, (first_walk_close,))
        opened = [call[1] for call in native.calls if call[0] == "fd"]
        self.assertEqual(native.closed, list(reversed(opened)))
        self.assertEqual(len(native.closed), len(set(native.closed)))

    def test_parent_replacement_refuses_and_positive_parent_link_drift_is_accepted(self):
        native = FakeNative()
        parent_path = COMMON_PARENT
        native.stat_sequences[parent_path] = [directory(6), directory(6),
                                               directory(99), directory(99)]
        reader = self.reopener(native)
        with self.assertRaises(ValueError) as raised:
            reader.reopened_lock(self.expected())
        self.assertEqual(str(raised.exception), "workspace parent changed")
        self.assertIs(reader.last_failure.primary, raised.exception)
        self.assertTrue(native.closed)
        self.assertEqual(len(native.closed), len(set(native.closed)))

        native = FakeNative()
        parent_fd = None
        original_pread = native.pread

        def drift_parent_links(handle, count, offset):
            nonlocal parent_fd
            if parent_fd is None:
                parent_fd = next(fd for fd, path in native.fd_paths.items()
                                 if path == COMMON_PARENT)
            native.fd_stats[parent_fd] = replace(native.fd_stats[parent_fd], st_nlink=3)
            return original_pread(handle, count, offset)

        native.pread = drift_parent_links
        result = self.reopener(native).reopened_lock(self.expected())
        self.assertIs(type(result), LockEvidence)
        self.assertEqual(native.fd_stats[parent_fd].st_nlink, 3)

    def test_cap_plus_one_malformed_pread_is_not_retried(self):
        native = FakeNative()
        expected = self.expected()
        native.pread_override = b"x" * (len(expected.lane.holder_bytes) + 2)
        reader = self.reopener(native)
        with self.assertRaises(ValueError) as raised:
            reader.reopened_lock(expected)
        self.assertIs(reader.last_failure.primary, raised.exception)
        self.assertEqual([call[0] for call in native.calls].count("pread"), 1)
        self.assertTrue(native.closed)
        self.assertEqual(len(native.closed), len(set(native.closed)))

        native = FakeNative()
        expected = self.expected()
        native.pread_override = b"x" * (len(expected.lane.holder_bytes) + 1)
        reader = self.reopener(native)
        with self.assertRaises(ValueError) as raised:
            reader.reopened_lock(expected)
        self.assertIs(reader.last_failure.primary, raised.exception)
        self.assertEqual([call[0] for call in native.calls].count("pread"), 1)
        opened = [call[1] for call in native.calls if call[0] == "fd"]
        self.assertEqual(native.closed, list(reversed(opened)))

    def test_observation_error_stays_primary_when_close_is_interrupted(self):
        native = FakeNative()
        observation = OSError(errno.EIO, "holder observation failed")
        later = KeyboardInterrupt("cleanup interrupted")
        native.pread_override = observation
        native.close_errors = [later]
        reader = self.reopener(native)
        with self.assertRaises(OSError) as raised:
            reader.reopened_lock(self.expected())
        self.assertIs(raised.exception, observation)
        self.assertIs(reader.last_failure.primary, observation)
        self.assertIs(reader.last_failure.observation_error, observation)
        self.assertEqual(reader.last_failure.close_errors, (later,))
        self.assertEqual(len(native.closed), len(set(native.closed)))
        opened = [call[1] for call in native.calls if call[0] == "fd"]
        self.assertEqual(native.closed, list(reversed(opened)))


if __name__ == "__main__":
    unittest.main()
