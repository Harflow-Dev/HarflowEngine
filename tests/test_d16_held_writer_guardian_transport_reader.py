"""Mock-only tests for the fixed guardian transport receipt reader."""

import hashlib
import os
import stat
import unittest
from types import SimpleNamespace

from d16_runtime.held_writer_guardian_transport_reader import Binding, Reader, NAME
from d16_runtime.held_writer_owner_handoff import Context, Handoff, Ports
from d16_runtime.policy import CustodyError
from d16_runtime.held_writer_guardian_transport_codec import encode
from test_d16_held_writer_guardian_transport_codec import fixture


PARENT = (7, 70, 503, stat.S_IFDIR | 0o700)
RECORDER = (11, 22, 503, stat.S_IFDIR | 0o700)


def metadata(device, inode, mode, size, *, uid=503, nlink=1):
    return SimpleNamespace(st_dev=device, st_ino=inode, st_uid=uid,
        st_mode=mode, st_nlink=nlink, st_size=size, st_mtime_ns=80,
        st_ctime_ns=90)


def directory_stat(pin):
    device, inode, uid, mode = pin
    return metadata(device, inode, mode, 0, uid=uid)


class FakeFilesystem:
    """Descriptor-relative fake; every effect is recorded and no host I/O occurs."""

    def __init__(self, raw, *, directory_metadata=None, file_metadata=None):
        self.raw = raw
        self.directory_metadata = directory_metadata or {3: directory_stat(PARENT),
                                                         4: directory_stat(RECORDER)}
        self.file_metadata = file_metadata or metadata(7, 72,
            stat.S_IFREG | 0o600, len(raw))
        self.calls, self.opens, self.reads, self.closes = [], [], [], []
        self.next_fd = 20
        self.offset = {}
        self.open_inodes = {}
        self.replace_named = False
        self.open_hook = None
        self.close_error = None
        self.close_return = None
        self.read_result = None
        self.second_raw = None
        self.zero = True
        self.drift = False

    def fstat(self, fd):
        self.calls.append(('fstat', fd))
        if fd in self.directory_metadata:
            return self.directory_metadata[fd]
        return self.file_metadata

    def path_stat(self, path):
        self.calls.append(('path_stat', path))
        return directory_stat(PARENT)

    def stat(self, name, *, dir_fd, follow_symlinks):
        self.calls.append(('stat', name, dir_fd, follow_symlinks))
        self.asserted_name = name
        self.asserted_dir_fd = dir_fd
        if name == NAME:
            inode = 73 if self.replace_named and self.opens else 72
            value = self.file_metadata
            return metadata(7, inode, value.st_mode, value.st_size,
                uid=value.st_uid, nlink=value.st_nlink)
        return directory_stat(RECORDER)

    def open(self, name, flags, *, dir_fd):
        self.calls.append(('open', name, flags, dir_fd))
        fd = self.next_fd
        self.next_fd += 1
        self.opens.append((name, flags, dir_fd, fd))
        self.open_inodes[fd] = 72
        self.offset[fd] = 0
        if self.open_hook:
            self.open_hook()
        return fd

    def read(self, fd, count):
        self.calls.append(('read', fd, count))
        if self.read_result is not None:
            return self.read_result
        start = self.offset[fd]
        raw = self.second_raw if fd == 21 and self.second_raw is not None else self.raw
        chunk = raw[start:start + count]
        self.offset[fd] += len(chunk)
        if not chunk and not self.zero:
            return b'x'
        return chunk

    def close(self, fd):
        self.calls.append(('close', fd))
        if self.close_error is not None:
            raise self.close_error
        self.closes.append(fd)
        return self.close_return


def handoff():
    inert = lambda *args, **kwargs: None
    ports = Ports(*(inert for _ in range(17)))
    return Handoff(ports, Context(object()))


def setup_reader(*, fs=None, expected=None, binding=None, guard=None):
    document, default_expected, _stdout, _ready, _final = fixture()
    raw = encode(document, expected=default_expected)
    expected = dict(default_expected) if expected is None else expected
    recorder = expected['recorder']
    recorder_pin = (recorder['device'], recorder['inode'], recorder['uid'], recorder['mode'])
    binding = binding or Binding(3, '/scratch/parent', PARENT,
        4, 'recorder', recorder_pin)
    fs = fs or FakeFilesystem(raw)
    guard = guard or handoff()
    reader = Reader(binding, filesystem=fs, guard=guard, expected=expected)
    return reader, fs, guard, raw


class GuardianTransportReaderTests(unittest.TestCase):
    def test_reads_fixed_leaf_twice_and_closes_both_original_handles(self):
        reader, fs, _guard, raw = setup_reader()
        receipt = reader.read(reader.binding)
        self.assertEqual(receipt.raw, raw)
        self.assertEqual(receipt.sha256, hashlib.sha256(raw).hexdigest())
        self.assertEqual(len(fs.opens), 2)
        for name, flags, dir_fd, _fd in fs.opens:
            self.assertEqual(name, NAME)
            self.assertEqual(dir_fd, 4)
            self.assertEqual(flags & os.O_ACCMODE, os.O_RDONLY)
            self.assertTrue(flags & os.O_NOFOLLOW)
            self.assertTrue(flags & os.O_NONBLOCK)
            self.assertTrue(flags & os.O_CLOEXEC)
        self.assertEqual(fs.closes, [20, 21])
        self.assertEqual([r['fd'] for r in reader.reads], [20, 21])
        self.assertTrue(all(r['zero'] and r['raw'] == raw for r in reader.reads))
        self.assertTrue(any(call[0] == 'stat' and call[1] == NAME and call[2] == 4
                            for call in fs.calls))

    def test_independent_parent_and_recorder_expectations_are_required(self):
        reader, fs, _guard, _raw = setup_reader()
        with self.assertRaises(CustodyError):
            reader.read(Binding(3, '/scratch/parent', PARENT, 4, 'recorder', RECORDER))
        self.assertEqual(fs.opens, [])

        _doc, expected, *_ = fixture()
        wrong = dict(expected, recorder=dict(expected['recorder'], inode=999))
        reader, fs, _guard, _raw = setup_reader(expected=wrong)
        with self.assertRaises(CustodyError):
            reader.read(reader.binding)
        self.assertEqual(fs.opens, [])

    def test_leaf_substitution_and_parent_directory_drift_refuse(self):
        raw = encode(fixture()[0], expected=fixture()[1])
        fs = FakeFilesystem(raw); fs.replace_named = True
        reader, fs, _guard, _raw = setup_reader(fs=fs)
        with self.assertRaises(CustodyError):
            reader.read(reader.binding)
        self.assertEqual(fs.closes, [])
        self.assertEqual(len(fs.opens), 1)

        fs = FakeFilesystem(raw, directory_metadata={3: directory_stat(PARENT),
            4: metadata(7, 99, stat.S_IFDIR | 0o700, 0)})
        reader, fs, _guard, _raw = setup_reader(fs=fs)
        with self.assertRaises(CustodyError):
            reader.read(reader.binding)
        self.assertEqual(fs.opens, [])

    def test_rejects_nonprivate_directory_and_receipt_metadata(self):
        variants = (
            (metadata(11, 22, stat.S_IFDIR | 0o700, 0, uid=502), None),
            (metadata(11, 22, stat.S_IFDIR | 0o750, 0), None),
            (metadata(11, 22, stat.S_IFDIR | 0o700, 0, nlink=2), None),
            (None, metadata(7, 72, stat.S_IFREG | 0o640, len(encode(fixture()[0], expected=fixture()[1])))),
            (None, metadata(7, 72, stat.S_IFREG | 0o600, len(encode(fixture()[0], expected=fixture()[1])), uid=502)),
            (None, metadata(7, 72, stat.S_IFREG | 0o600, len(encode(fixture()[0], expected=fixture()[1])), nlink=2)),
        )
        for directory, file in variants:
            with self.subTest(directory=directory, file=file):
                dir_meta = {3: directory_stat(PARENT), 4: directory} if directory else None
                fs = FakeFilesystem(encode(fixture()[0], expected=fixture()[1]), directory_metadata=dir_meta,
                                    file_metadata=file)
                reader, fs, _guard, _raw = setup_reader(fs=fs)
                with self.assertRaises(CustodyError):
                    reader.read(reader.binding)
                self.assertEqual(fs.closes, [])

    def test_rejects_nonbytes_truncation_oversize_and_metadata_drift(self):
        document, expected, *_ = fixture()
        raw = encode(document, expected=expected)
        candidates = []
        fs = FakeFilesystem(raw); fs.read_result = bytearray(raw)
        candidates.append(fs)
        fs = FakeFilesystem(raw[:-1]); fs.file_metadata = metadata(7, 72,
            stat.S_IFREG | 0o600, len(raw))
        candidates.append(fs)
        fs = FakeFilesystem(raw); fs.file_metadata = metadata(7, 72,
            stat.S_IFREG | 0o600, 196609)
        candidates.append(fs)
        fs = FakeFilesystem(raw); fs.drift = True; fs.replace_named = True
        candidates.append(fs)
        for fs in candidates:
            with self.subTest(fs=fs):
                reader, fs, _guard, _raw = setup_reader(fs=fs)
                with self.assertRaises(CustodyError):
                    reader.read(reader.binding)

        fs = FakeFilesystem(raw); fs.zero = False
        reader, fs, _guard, _raw = setup_reader(fs=fs)
        with self.assertRaises(CustodyError):
            reader.read(reader.binding)
        self.assertEqual(len(fs.opens), 1)
        self.assertEqual(fs.closes, [])

    def test_second_read_content_change_refuses_before_any_close(self):
        document, expected, *_ = fixture()
        changed = dict(document, eligible=False)
        raw = encode(document, expected=expected)
        changed_raw = encode(changed, expected=expected)
        fs = FakeFilesystem(raw)
        fs.second_raw = changed_raw
        reader, fs, _guard, _raw = setup_reader(fs=fs)
        with self.assertRaises(CustodyError):
            reader.read(reader.binding)
        self.assertEqual(len(fs.opens), 2)
        self.assertEqual(fs.closes, [])

    def test_post_open_interruption_retains_returned_original_and_never_retries(self):
        reader, fs, guard, _raw = setup_reader()
        interrupt = KeyboardInterrupt()
        fs.open_hook = lambda: setattr(guard, 'interruption', interrupt)
        with self.assertRaises(KeyboardInterrupt) as caught:
            reader.read(reader.binding)
        self.assertIs(caught.exception, interrupt)
        self.assertEqual(reader.handles, [20])
        self.assertEqual(fs.closes, [])
        with self.assertRaises(CustodyError):
            reader.read(reader.binding)
        self.assertEqual(len(fs.opens), 1)

    def test_close_failure_retains_both_handles_without_retry_or_more_effects(self):
        reader, fs, _guard, _raw = setup_reader()
        fs.close_error = OSError('close failed')
        with self.assertRaises(OSError):
            reader.read(reader.binding)
        self.assertEqual(reader.handles, [20, 21])
        self.assertEqual(reader.closed, [])
        self.assertEqual([call[0] for call in fs.calls].count('close'), 1)
        count = len(fs.calls)
        with self.assertRaises(CustodyError):
            reader.read(reader.binding)
        self.assertEqual(len(fs.calls), count)

    def test_non_none_close_result_is_unknown_and_never_retried(self):
        reader, fs, _guard, _raw = setup_reader()
        fs.close_return = 0
        with self.assertRaises(CustodyError):
            reader.read(reader.binding)
        self.assertEqual(reader.handles, [20, 21])
        self.assertEqual(reader.closed, [])
        self.assertEqual([call[0] for call in fs.calls].count('close'), 1)

    def test_shared_parent_recorder_identity_is_refused_before_open(self):
        _document, expected, _stdout, *_ = fixture()
        expected = dict(expected, recorder=dict(expected['recorder'], device=PARENT[0],
                                                inode=PARENT[1]))
        binding = Binding(3, '/scratch/parent', PARENT, 4, 'recorder', PARENT)
        reader, fs, _guard, _raw = setup_reader(expected=expected, binding=binding)
        with self.assertRaises(CustodyError):
            reader.read(reader.binding)
        self.assertEqual(fs.opens, [])


if __name__ == '__main__':
    unittest.main()
