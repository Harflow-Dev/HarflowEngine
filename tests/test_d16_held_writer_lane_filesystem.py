"""Fake-descriptor tests for the mandatory native lane filesystem facade."""

import errno
import stat
import unittest
from dataclasses import dataclass, replace

from d16_runtime.held_writer_lane_filesystem import (
    LaneFilesystem, NativeFileFlags, node_stat,
)
from d16_runtime.held_writer_lane import (
    ClaimState, Disposition, OriginalWait, ProcessIdentity, ReleaseProof, WrapperAudit,
)
from d16_runtime.held_writer_native_lane import NativeLanePorts
from d16_runtime.policy import CustodyError


@dataclass(frozen=True)
class RawStat:
    st_dev: int = 1
    st_ino: int = 1
    st_uid: int = 503
    st_mode: int = stat.S_IFDIR | 0o755
    st_nlink: int = 2
    st_size: int = 0


def directory(dev, ino, mode=0o755, nlink=2):
    return RawStat(dev, ino, 503, stat.S_IFDIR | mode, nlink, 0)


def regular(dev, ino, mode=0o600, nlink=1, size=0):
    return RawStat(dev, ino, 503, stat.S_IFREG | mode, nlink, size)


class NativeOps:
    def __init__(self):
        self.calls = []
        self.next_fd = 10
        self.fd_paths = {}
        self.fd_stats = {}
        self.name_stats = {"/": directory(1, 1)}
        self.dir_entries = {"/": []}
        self.name_stat_sequences = {}
        self.fstat_sequences = {}
        self.contents = {}
        self.pread_chunk = None
        self.pread_result = None
        self.listdir_names = (".", "..", "holder", "journal")
        self.listdir_error = None
        self.openat_error = None
        self.write_error = None
        self.write_result = None
        self.fsync_error = None
        self.mkdir_error = None
        self.unlink_error = None
        self.close_error = None
        self.close_errors = []
        self.cursor = {}
        self.owned_initial_cursors = []
        self.completed_lists = []
        self.closed = []
        self.dup_handles = []
        self.next_inode = 1000
        self.dot_stat_override = None

    def add_path(self, path, raw):
        self.name_stats[path] = raw

    def _new_fd(self, path, raw):
        fd = self.next_fd
        self.next_fd += 1
        self.fd_paths[fd] = path
        self.fd_stats[fd] = raw
        self.cursor[fd] = 37
        if stat.S_ISDIR(raw.st_mode):
            self.dir_entries.setdefault(path, [])
        self.calls.append(("new_fd", fd, path))
        return fd

    def open(self, path, flags):
        self.calls.append(("open", path, flags))
        raw = self.name_stats[path]
        return self._new_fd(path, raw)

    def openat(self, parent, name, flags, mode):
        self.calls.append(("openat", parent, name, flags, mode))
        if self.openat_error is not None:
            raise self.openat_error
        parent_path = self.fd_paths[parent].rstrip("/")
        if name == ".":
            raw = self.dot_stat_override or self.fd_stats[parent]
            fd = self._new_fd(parent_path, raw)
            self.cursor[fd] = 0
            return fd
        path = parent_path + "/" + name
        raw = self.name_stats.get(path)
        if raw is None and flags & FLAGS.CREAT:
            raw = regular(1, self.next_inode, mode=mode, nlink=1, size=0)
            self.next_inode += 1
            self.name_stats[path] = raw
            self.dir_entries.setdefault(parent_path, []).append(name)
            self.contents[path] = b""
        if raw is None:
            raise OSError(errno.ENOENT, "missing child")
        return self._new_fd(path, raw)

    def fstatat(self, parent, name, *, follow_symlinks):
        path = self.fd_paths[parent].rstrip("/") + "/" + name
        self.calls.append(("fstatat", parent, name, follow_symlinks))
        sequence = self.name_stat_sequences.get(path)
        if sequence:
            raw = sequence.pop(0)
            if len(sequence) == 0:
                self.name_stat_sequences.pop(path, None)
            if isinstance(raw, BaseException):
                raise raw
            return raw
        if path not in self.name_stats:
            raise OSError(errno.ENOENT, "missing name")
        return self.name_stats[path]

    def fstat(self, handle):
        self.calls.append(("fstat", handle))
        sequence = self.fstat_sequences.get(handle)
        if sequence:
            raw = sequence.pop(0)
            if len(sequence) == 0:
                self.fstat_sequences.pop(handle, None)
            if isinstance(raw, BaseException):
                raise raw
            return raw
        return self.fd_stats[handle]

    def pread(self, handle, count, offset):
        self.calls.append(("pread", handle, count, offset))
        if self.pread_result is not None:
            result = self.pread_result
            if isinstance(result, BaseException):
                raise result
            return result
        data = self.contents[self.fd_paths[handle]]
        bound = count if self.pread_chunk is None else min(count, self.pread_chunk)
        return data[offset:offset + bound]

    def write(self, handle, data):
        self.calls.append(("write", handle, data))
        if self.write_error is not None:
            raise self.write_error
        result = len(data) if self.write_result is None else self.write_result
        if result == len(data) and handle in self.fd_paths:
            path = self.fd_paths[handle]
            self.contents[path] = self.contents.get(path, b"") + data
            updated = replace(self.fd_stats[handle], st_size=len(self.contents[path]))
            self.name_stats[path] = updated
            for fd, fd_path in self.fd_paths.items():
                if fd_path == path:
                    self.fd_stats[fd] = updated
        return result

    def mkdirat(self, parent, name, mode):
        self.calls.append(("mkdirat", parent, name, mode))
        if self.mkdir_error is not None:
            raise self.mkdir_error
        parent_path = self.fd_paths[parent]
        path = parent_path.rstrip("/") + "/" + name
        if path in self.name_stats:
            raise OSError(errno.EEXIST, "already exists")
        self.name_stats[path] = directory(1, self.next_inode, mode=mode)
        self.next_inode += 1
        self.dir_entries.setdefault(path, [])
        self.dir_entries.setdefault(parent_path, []).append(name)

    def unlinkat(self, parent, name, flags):
        self.calls.append(("unlinkat", parent, name, flags))
        if self.unlink_error is not None:
            raise self.unlink_error
        parent_path = self.fd_paths[parent]
        path = parent_path.rstrip("/") + "/" + name
        self.name_stats.pop(path)
        self.dir_entries[parent_path].remove(name)
        for fd, fd_path in self.fd_paths.items():
            if fd_path == path:
                self.fd_stats[fd] = replace(self.fd_stats[fd], st_nlink=0)
        if flags == FLAGS.REMOVEDIR:
            self.dir_entries.pop(path, None)

    def dup(self, handle):
        self.calls.append(("dup", handle))
        path = self.fd_paths[handle]
        duplicate = self._new_fd(path, self.fd_stats[handle])
        self.cursor[duplicate] = self.cursor[handle]
        self.dup_handles.append(duplicate)
        return duplicate

    def listdir_owned(self, duplicate):
        self.calls.append(("listdir_owned", duplicate))
        path = self.fd_paths[duplicate]
        self.owned_initial_cursors.append(self.cursor[duplicate])
        self.cursor[duplicate] += 1
        names = tuple(self.dir_entries.get(path, self.listdir_names))
        self.completed_lists.append((duplicate, names))
        self.close(duplicate)
        if self.listdir_error is not None:
            raise self.listdir_error
        return names

    def fsync(self, handle):
        self.calls.append(("fsync", handle))
        if self.fsync_error is not None:
            raise self.fsync_error

    def close(self, handle):
        self.calls.append(("close", handle))
        self.closed.append(handle)
        self.fd_paths.pop(handle, None)
        if self.close_errors:
            failure = self.close_errors.pop(0)
            if failure is not None:
                raise failure
        if self.close_error is not None:
            raise self.close_error


FLAGS = NativeFileFlags(
    RDONLY=1, RDWR=2, CREAT=4, EXCL=8, DIRECTORY=16,
    NOFOLLOW=32, CLOEXEC=64, NONBLOCK=128, REMOVEDIR=256,
)


class LaneFilesystemTests(unittest.TestCase):
    def facade(self, native=None, flags=FLAGS):
        return LaneFilesystem(native or NativeOps(), flags, mask_pin=0o022)

    def test_constructor_requires_exact_mask_flags_and_native_operations(self):
        native = NativeOps()
        with self.assertRaises(ValueError):
            LaneFilesystem(native, FLAGS, mask_pin=0o027)
        with self.assertRaises(ValueError):
            LaneFilesystem(native, NativeFileFlags(1, 2, 4, 8, 16, 0, 64, 128, 256),
                           mask_pin=0o022)
        with self.assertRaises(ValueError):
            LaneFilesystem(native, NativeFileFlags(1, 2, 4, 4, 16, 32, 64, 128, 256),
                           mask_pin=0o022)
        with self.assertRaises(ValueError):
            LaneFilesystem(object(), FLAGS, mask_pin=0o022)
        with self.assertRaises(ValueError):
            LaneFilesystem(native, FLAGS, mask_pin=True)

    def test_node_stat_preserves_kind_permission_identity_and_zero_links(self):
        observed = node_stat(RawStat(3, 19, 503, stat.S_IFREG | 0o640, 0, 11))
        self.assertEqual(observed.identity.device, 3)
        self.assertEqual(observed.identity.inode, 19)
        self.assertEqual(observed.uid, 503)
        self.assertEqual(observed.mode, 0o640)
        self.assertEqual(observed.kind, "regular")
        self.assertEqual(observed.nlink, 0)
        for kind, file_kind in (("directory", stat.S_IFDIR),
                                ("symlink", stat.S_IFLNK),
                                ("fifo", stat.S_IFIFO),
                                ("socket", stat.S_IFSOCK),
                                ("character", stat.S_IFCHR),
                                ("block", stat.S_IFBLK)):
            with self.subTest(kind=kind):
                raw = RawStat(1, 2, 503, file_kind | 0o700, 1, 0)
                self.assertEqual(node_stat(raw).kind, kind)
        with self.assertRaises(ValueError):
            node_stat(RawStat(-1, 1))

    def test_directory_and_exclusive_regular_open_use_exact_required_flags(self):
        native = NativeOps()
        native.add_path("/private", directory(1, 2))
        native.add_path("/private/case", regular(1, 3))
        fs = self.facade(native)
        root = native._new_fd("/", native.name_stats["/"])
        directory_fd = fs.open(root, "private", kind="directory", nofollow=True,
                               cloexec=True, exclusive=False, mode=None)
        regular_fd = fs.open(directory_fd, "case", kind="regular", nofollow=True,
                             cloexec=True, exclusive=True, mode=0o600)
        opens = [c for c in native.calls if c[0] == "openat"]
        self.assertEqual(opens[0][3], FLAGS.RDONLY | FLAGS.DIRECTORY | FLAGS.NOFOLLOW | FLAGS.CLOEXEC)
        self.assertIsNone(opens[0][4])
        self.assertEqual(opens[1][3], FLAGS.RDWR | FLAGS.CREAT | FLAGS.EXCL |
                         FLAGS.NOFOLLOW | FLAGS.CLOEXEC | FLAGS.NONBLOCK)
        self.assertEqual(opens[1][4], 0o600)
        self.assertEqual((directory_fd, regular_fd), (11, 12))

    def test_open_roles_reject_missing_guards_wrong_mode_and_unsupported_combinations(self):
        native = NativeOps()
        fs = self.facade(native)
        for kwargs in (
            dict(kind="directory", nofollow=False, cloexec=True, exclusive=False, mode=None),
            dict(kind="directory", nofollow=True, cloexec=False, exclusive=False, mode=None),
            dict(kind="regular", nofollow=True, cloexec=True, exclusive=True, mode=0o777),
            dict(kind="regular", nofollow=True, cloexec=True, exclusive=True, mode=True),
            dict(kind="socket", nofollow=True, cloexec=True, exclusive=False, mode=None),
        ):
            with self.subTest(kwargs=kwargs):
                with self.assertRaises(ValueError):
                    fs.open(10, "item", **kwargs)
        self.assertEqual(native.calls, [])

    def test_bind_parent_walks_and_rechecks_canonical_identity_and_close_ownership(self):
        native = NativeOps()
        native.add_path("/private", directory(1, 2))
        native.add_path("/private/var", directory(1, 3))
        native.add_path("/private/var/tmp", directory(1, 4))
        fs = self.facade(native)
        parent = fs.bind_parent("/private/var/tmp")
        self.assertEqual((parent.identity.device, parent.identity.inode), (1, 4))
        self.assertEqual(native.closed, [12, 11, 10])
        final_handle = parent.handle
        self.assertIn(final_handle, native.fd_paths)
        self.assertIs(parent.verify(), True)
        self.assertIn(final_handle, native.fd_paths)
        self.assertEqual(native.closed[-3:], [16, 15, 14])
        directory_open_flags = [c[3] for c in native.calls if c[0] == "openat"]
        self.assertTrue(directory_open_flags)
        self.assertTrue(all(f == FLAGS.RDONLY | FLAGS.DIRECTORY | FLAGS.NOFOLLOW | FLAGS.CLOEXEC
                            for f in directory_open_flags))

    def test_component_replacement_refuses_and_closes_every_walk_handle(self):
        native = NativeOps()
        native.add_path("/private", directory(1, 2))
        native.add_path("/private/tmp", directory(1, 3))
        native.add_path("/private/tmp/work", directory(1, 4))
        native.name_stat_sequences["/private/tmp/work"] = [
            directory(1, 4), directory(1, 99)]
        fs = self.facade(native)
        with self.assertRaises(ValueError):
            fs.bind_parent("/private/tmp/work")
        self.assertEqual(native.closed, [13, 12, 11, 10])
        self.assertNotIn(13, native.fd_paths)

    def test_noncanonical_walk_path_refuses_before_native_calls(self):
        for path in ("relative", "/private//tmp", "/private/./tmp", "/private/../tmp",
                     "/private/tmp/"):
            with self.subTest(path=path):
                native = NativeOps()
                with self.assertRaises(ValueError):
                    self.facade(native)._walk(path)
                self.assertEqual(native.calls, [])

    def test_read_uses_bounded_pread_short_reads_and_does_not_touch_cursor(self):
        native = NativeOps()
        native.add_path("/data", regular(1, 12, mode=0o600, size=6))
        fd = native._new_fd("/data", native.name_stats["/data"])
        native.contents["/data"] = b"abcdef"
        native.pread_chunk = 2
        fs = self.facade(native)
        self.assertEqual(fs.read(fd, 5), b"abcde")
        self.assertEqual([c[3] for c in native.calls if c[0] == "pread"], [0, 2, 4])
        self.assertEqual(native.cursor[fd], 37)
        self.assertEqual([c[2] for c in native.calls if c[0] == "pread"], [5, 3, 1])

    def test_read_through_eof_and_cap_plus_one_observation(self):
        native = NativeOps()
        native.add_path("/short", regular(1, 20, size=3))
        native.add_path("/long", regular(1, 21, size=6))
        short = native._new_fd("/short", native.name_stats["/short"])
        long = native._new_fd("/long", native.name_stats["/long"])
        native.contents.update({"/short": b"abc", "/long": b"abcdef"})
        fs = self.facade(native)
        self.assertEqual(fs.read(short, 8), b"abc")
        self.assertEqual(fs.read(long, 5), b"abcde")
        offsets = [c[3] for c in native.calls if c[0] == "pread"]
        self.assertEqual(offsets, [0, 3, 0])

        native.add_path("/premature", regular(1, 22, size=6))
        premature = native._new_fd("/premature", native.name_stats["/premature"])
        native.contents["/premature"] = b"abc"
        with self.assertRaises(ValueError):
            fs.read(premature, 8)
        offsets = [c[3] for c in native.calls if c[0] == "pread"]
        self.assertEqual(offsets[-2:], [0, 3])

    def test_read_refuses_nonregular_changed_descriptor_and_invalid_pread(self):
        native = NativeOps()
        native.add_path("/dir", directory(1, 1))
        native.add_path("/file", regular(1, 2, size=4))
        directory_fd = native._new_fd("/dir", native.name_stats["/dir"])
        file_fd = native._new_fd("/file", native.name_stats["/file"])
        fs = self.facade(native)
        with self.assertRaises(ValueError):
            fs.read(directory_fd, 10)
        self.assertNotIn("pread", [c[0] for c in native.calls])

        native.contents["/file"] = b"data"
        native.fstat_sequences[file_fd] = [regular(1, 2, size=4), regular(1, 3, size=4)]
        with self.assertRaises(ValueError):
            fs.read(file_fd, 4)

        native.fstat_sequences.clear()
        native.pread_result = bytearray(b"data")
        with self.assertRaises(ValueError):
            fs.read(file_fd, 4)
        native.pread_result = b"12345"
        with self.assertRaises(ValueError):
            fs.read(file_fd, 4)

    def test_missing_positional_read_capability_refuses_constructor(self):
        native = NativeOps()
        native.pread = None
        with self.assertRaises(ValueError):
            self.facade(native)

    def test_listdir_uses_owned_stream_and_preserves_original_on_success_and_failure(self):
        native = NativeOps()
        original = native._new_fd("/case", directory(1, 9))
        native.dir_entries["/case"] = ["holder", "journal"]
        fs = self.facade(native)
        original_cursor = native.cursor[original]
        native.cursor[original] = 91
        original_cursor = 91
        self.assertEqual(fs.listdir(original), ("holder", "journal"))
        owned = [c[1] for c in native.calls if c[0] == "listdir_owned"][-1]
        self.assertEqual(native.closed, [owned])
        openat = [c for c in native.calls if c[0] == "openat"][-1]
        self.assertEqual(openat, ("openat", original, ".",
                         FLAGS.RDONLY | FLAGS.DIRECTORY | FLAGS.NOFOLLOW | FLAGS.CLOEXEC, None))
        self.assertNotEqual(owned, original)
        self.assertEqual(native.owned_initial_cursors, [0])
        self.assertNotIn("dup", [c[0] for c in native.calls])
        self.assertIn(original, native.fd_paths)
        self.assertEqual(native.cursor[original], original_cursor)
        self.assertEqual(fs.listdir(original), ("holder", "journal"))
        self.assertEqual(native.cursor[original], original_cursor)

        failure = OSError(errno.EIO, "list failed")
        native.listdir_error = failure
        with self.assertRaises(OSError) as raised:
            fs.listdir(original)
        self.assertIs(raised.exception, failure)
        self.assertEqual(native.closed[-1],
                         [c[1] for c in native.calls if c[0] == "listdir_owned"][-1])
        self.assertIn(original, native.fd_paths)
        self.assertEqual(native.cursor[original], original_cursor)
        self.assertEqual([c[0] for c in native.calls].count("listdir_owned"), 3)

    def test_listdir_refuses_non_directory_and_new_stream_inode_before_handoff(self):
        native = NativeOps()
        regular_fd = native._new_fd("/file", regular(1, 44))
        fs = self.facade(native)
        with self.assertRaises(ValueError):
            fs.listdir(regular_fd)
        self.assertNotIn("openat", [c[0] for c in native.calls])

        native = NativeOps()
        original = native._new_fd("/case", directory(1, 45))
        native.dot_stat_override = directory(1, 999)
        fs = self.facade(native)
        with self.assertRaises(ValueError):
            fs.listdir(original)
        self.assertEqual(native.closed, [11])
        self.assertIn(original, native.fd_paths)
        self.assertNotIn("listdir_owned", [c[0] for c in native.calls])

    def test_listdir_original_drift_and_new_fstat_failure_close_only_stream(self):
        native = NativeOps()
        original = native._new_fd("/case", directory(1, 46))
        native.fstat_sequences[original] = [directory(1, 46), directory(1, 47)]
        fs = self.facade(native)
        with self.assertRaises(ValueError):
            fs.listdir(original)
        self.assertEqual(native.closed, [11])
        self.assertIn(original, native.fd_paths)
        self.assertNotIn("listdir_owned", [c[0] for c in native.calls])

        native = NativeOps()
        original = native._new_fd("/case", directory(1, 48))
        failure, close_error = (OSError(errno.EIO, "stream stat failed"),
                                OSError(errno.EBADF, "close failed"))
        native.fstat_sequences[11] = [failure]
        native.close_error = close_error
        fs = self.facade(native)
        with self.assertRaises(OSError) as raised:
            fs.listdir(original)
        self.assertIs(raised.exception, failure)
        self.assertIs(raised.exception.__cause__, close_error)
        self.assertEqual(native.closed, [11])
        self.assertIn(original, native.fd_paths)

    def test_parent_verify_success_followed_by_temporary_close_failures(self):
        native = NativeOps()
        native.add_path("/private", directory(1, 2))
        native.add_path("/private/var", directory(1, 3))
        native.add_path("/private/var/tmp", directory(1, 4))
        parent = self.facade(native).bind_parent("/private/var/tmp")
        retained = parent.handle
        initial_closed_count = len(native.closed)
        failures = [OSError(errno.EIO, "first temporary close")]
        failures.extend(OSError(errno.EBADF, f"later temporary close {i}")
                        for i in range(3))
        native.close_errors = failures.copy()
        with self.assertRaises(OSError) as raised:
            parent.verify()
        self.assertIs(raised.exception, failures[0])
        self.assertIs(raised.exception.__cause__, failures[-1])
        temporary_closed = native.closed[initial_closed_count:]
        self.assertEqual(temporary_closed, [17, 16, 15, 14])
        self.assertEqual(len(temporary_closed), len(set(temporary_closed)))
        self.assertIn(retained, native.fd_paths)
        self.assertNotIn(retained, temporary_closed)

    def test_successful_owned_listing_with_close_failure_keeps_original_and_no_result(self):
        native = NativeOps()
        original = native._new_fd("/case", directory(1, 49))
        native.dir_entries["/case"] = ["holder", "journal"]
        failure = OSError(errno.EIO, "owned listing stream close")
        native.close_errors = [failure]
        fs = self.facade(native)
        with self.assertRaises(OSError) as raised:
            fs.listdir(original)
        self.assertIs(raised.exception, failure)
        self.assertEqual(native.completed_lists, [(11, ("holder", "journal"))])
        self.assertEqual(native.closed, [11])
        self.assertIn(original, native.fd_paths)
        self.assertNotIn(11, native.fd_paths)
        self.assertEqual([c[0] for c in native.calls].count("listdir_owned"), 1)

    def test_directory_walk_requires_real_root_and_component_and_allows_positive_link_drift(self):
        native = NativeOps()
        native.name_stats["/"] = RawStat(1, 1, 503, stat.S_IFLNK | 0o755, 1, 0)
        fs = self.facade(native)
        with self.assertRaises(ValueError):
            fs.bind_parent("/")
        self.assertEqual(native.closed, [10])
        root_open = [c for c in native.calls if c[0] == "open"]
        self.assertEqual(root_open, [("open", "/", FLAGS.RDONLY | FLAGS.DIRECTORY |
                                    FLAGS.NOFOLLOW | FLAGS.CLOEXEC)])

        native = NativeOps()
        native.add_path("/private", RawStat(1, 2, 503, stat.S_IFLNK | 0o755, 1, 0))
        with self.assertRaises(ValueError):
            self.facade(native).bind_parent("/private")
        self.assertEqual([c[0] for c in native.calls].count("openat"), 0)

        native = NativeOps()
        native.add_path("/private", directory(1, 2, nlink=2))
        native.name_stat_sequences["/private"] = [directory(1, 2, nlink=2),
                                                    directory(1, 2, nlink=3)]
        binding = self.facade(native).bind_parent("/private")
        self.assertEqual(binding.identity.inode, 2)

    def test_write_sync_and_native_errors_propagate_once_without_retry(self):
        native = NativeOps()
        fs = self.facade(native)
        original = OSError(errno.EINTR, "interrupted write")
        native.write_error = original
        with self.assertRaises(OSError) as raised:
            fs.write(41, b"payload")
        self.assertIs(raised.exception, original)
        self.assertEqual([c[0] for c in native.calls].count("write"), 1)

        native.write_error = None
        native.write_result = 2
        self.assertEqual(fs.write(41, b"payload"), 2)
        self.assertEqual([c[0] for c in native.calls].count("write"), 2)
        native.write_result = None
        self.assertEqual(fs.write(41, b"payload"), len(b"payload"))
        native.fsync_error = OSError(errno.EIO, "sync failed")
        with self.assertRaises(OSError) as raised:
            fs.fsync(41)
        self.assertIs(raised.exception, native.fsync_error)
        self.assertEqual([c[0] for c in native.calls].count("fsync"), 1)

        native.openat_error = OSError(errno.ENOENT, "missing")
        with self.assertRaises(OSError) as raised:
            fs.open(40, "absent", kind="directory", nofollow=True,
                    cloexec=True, exclusive=False, mode=None)
        self.assertIs(raised.exception, native.openat_error)
        self.assertEqual([c[0] for c in native.calls].count("openat"), 1)

        native.mkdir_error = OSError(errno.EEXIST, "already exists")
        with self.assertRaises(OSError) as raised:
            fs.mkdir(40, "case", 0o700)
        self.assertIs(raised.exception, native.mkdir_error)
        self.assertEqual([c[0] for c in native.calls].count("mkdirat"), 1)

        native.unlink_error = OSError(errno.ENOENT, "missing entry")
        with self.assertRaises(OSError) as raised:
            fs.rmdir(40, "case")
        self.assertIs(raised.exception, native.unlink_error)
        unlink = [c for c in native.calls if c[0] == "unlinkat"]
        self.assertEqual(unlink, [("unlinkat", 40, "case", FLAGS.REMOVEDIR)])

    def test_relative_names_and_mutating_modes_are_strict(self):
        native = NativeOps()
        fs = self.facade(native)
        for bad in ("", ".", "..", "a/b", "bad\x00name"):
            with self.subTest(name=bad):
                with self.assertRaises(ValueError):
                    fs.stat(10, bad, nofollow=True)
        for mode in (0o777, 0o711, True):
            with self.subTest(mode=mode):
                with self.assertRaises(ValueError):
                    fs.mkdir(10, "case", mode)
        self.assertEqual(native.calls, [])

    def test_native_lane_acquire_readback_audit_and_controlled_release(self):
        native = NativeOps()
        native.add_path("/workspace", directory(1, 2, mode=0o755))
        native.add_path("/private", directory(1, 3, mode=0o700))
        fs = self.facade(native)
        workspace = fs.bind_parent("/workspace")
        private = fs.bind_parent("/private")
        wrapper = ProcessIdentity(700, 503, "wrapper-start", "boot-1")
        ports = NativeLanePorts(fs, workspace, private, wrapper, "test-lane",
            lambda: "2026-12-04T12:00:00Z")
        packet, nonce = "a" * 64, "b" * 32
        lock = ports.acquire(packet, nonce, wrapper)
        self.assertIsNotNone(lock)
        self.assertTrue(ports.verify_lock(lock))
        self.assertEqual(fs.listdir(lock.lock_handle), ("holder",))
        holder_name = ("fstatat", lock.lock_handle, "holder", False)
        self.assertIn(holder_name, native.calls)
        self.assertTrue(any(c[0] == "pread" and c[1] == ports.holder_handle
                            for c in native.calls))
        self.assertFalse(ports.unlink_attempted)
        self.assertFalse(ports.rmdir_attempted)

        child = ProcessIdentity(701, 503, "child-start", "boot-1")
        child_wait = OriginalWait(child, 80 << 8)
        proof = ReleaseProof(lock.binding, child, Disposition.SETTLED_HEALTHY,
            ClaimState.VERIFIED_CONSUMED, (child,), (child_wait,), "c" * 64)
        audit = WrapperAudit(lock.binding, child_wait, proof)
        self.assertTrue(ports.persist_audit(audit))
        self.assertTrue(ports.audited)
        unlink_count = len([c for c in native.calls if c[0] == "unlinkat"])
        self.assertEqual(unlink_count, 0)
        self.assertTrue(ports.unlink_holder(lock))
        self.assertEqual(ports.unlinked, True)
        holder_stat = fs.fstat(ports.holder_handle)
        self.assertEqual(holder_stat.nlink, 0)
        self.assertTrue(ports.remove_directory(lock))
        self.assertTrue(ports.removed)
        self.assertEqual(fs.fstat(lock.lock_handle).nlink, 0)
        self.assertEqual(ports.post_rmdir_state, "absent")
        operations = [c for c in native.calls if c[0] == "unlinkat"]
        self.assertEqual(operations, [
            ("unlinkat", lock.lock_handle, "holder", 0),
            ("unlinkat", workspace.handle, "build-lane.lock", FLAGS.REMOVEDIR),
        ])
        audit_sync = next(i for i, c in enumerate(native.calls)
                          if c == ("fsync", ports.audit_handle))
        first_remove = next(i for i, c in enumerate(native.calls) if c[0] == "unlinkat")
        self.assertLess(audit_sync, first_remove)


if __name__ == "__main__":
    unittest.main()
