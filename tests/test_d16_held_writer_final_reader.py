"""Mock-only tests for fixed guardian final-recorder reads."""

import os
import stat
import unittest
from types import SimpleNamespace

from d16_runtime.held_writer_final_reader import FinalReader
from d16_runtime.policy import CustodyError


class FinalFilesystem:
    def __init__(self, files=None):
        self.files = dict(files or {"held-final.json": b"final", "held-retained.json": b"retained"})
        self.calls, self.opens, self.closed = [], [], []
        self.next_fd = 30
        self.fd_name = {}
        self.open_count = {}
        self.directory = self.stat(4, 40, stat.S_IFDIR | 0o700, 0, uid=503)
        self.change_reopened = False
        self.oversize_name = None

    @staticmethod
    def stat(device, inode, mode, size, uid=503):
        return SimpleNamespace(st_dev=device, st_ino=inode, st_mode=mode,
            st_size=size, st_uid=uid, st_nlink=1, st_mtime_ns=50, st_ctime_ns=60)

    def fstat(self, fd):
        self.calls.append(("fstat", fd))
        if fd == 9: return self.directory
        name = self.fd_name[fd]
        count = self.open_count[name]
        inode = 80
        if self.change_reopened and count == 2: inode = 81
        size = getattr(self, "oversize_size", 100_000) if name == self.oversize_name else len(self.files[name])
        return self.stat(4, inode, stat.S_IFREG | 0o600, size)

    def open(self, name, flags, *, dir_fd):
        self.calls.append(("open", name, flags, dir_fd))
        self.opens.append((name, flags, dir_fd))
        if dir_fd != 9: raise OSError("wrong directory descriptor")
        self.open_count[name] = self.open_count.get(name, 0) + 1
        fd = self.next_fd; self.next_fd += 1
        self.fd_name[fd] = name
        return fd

    def read(self, fd, count):
        name = self.fd_name[fd]
        self.calls.append(("read", fd, count))
        data = self.files[name]
        offset = getattr(self, "offset_"+str(fd), 0)
        chunk = data[offset:offset+count]
        setattr(self, "offset_"+str(fd), offset+len(chunk))
        return chunk

    def close(self, fd):
        self.calls.append(("close", fd)); self.closed.append(fd)


class FinalReaderTests(unittest.TestCase):
    def make_reader(self, fs=None, *, deadline=1000, recorder=None):
        fs = FinalFilesystem() if fs is None else fs
        receipts = []
        ticks = iter(range(1, 500))
        reader = FinalReader(9, expected_directory=dict(device=4, inode=40, uid=503,
            mode=stat.S_IFDIR | 0o700), deadline_ns=deadline, filesystem=fs,
            now_ns=lambda: next(ticks), recorder=(lambda *row: receipts.append(row))
                if recorder is None else recorder)
        return reader, fs, receipts

    def test_only_fixed_final_names_and_exact_caps_are_read(self):
        reader, fs, receipts = self.make_reader()
        final = reader("held-final.json", 16384)
        retained = reader("held-retained.json", 33554432)
        self.assertEqual(final, dict(data=b"final", device=4, inode=80, kind="regular"))
        self.assertEqual(retained["data"], b"retained")
        self.assertEqual([name for name, _flags, _dirfd in fs.opens],
                         ["held-final.json", "held-final.json",
                          "held-retained.json", "held-retained.json"])
        for _name, flags, dirfd in fs.opens:
            self.assertEqual(dirfd, 9)
            self.assertTrue(flags & os.O_NOFOLLOW)
            self.assertTrue(flags & os.O_CLOEXEC)
            self.assertTrue(flags & os.O_NONBLOCK)
        self.assertIn("case-read-superseding", [row[0] for row in receipts])

        for name, cap in (("held-ready.json", 16384), ("held-retained.json", 16384),
                          ("held-final.json", 16383), ("held-final.json", True)):
            reader, fs, _ = self.make_reader()
            with self.assertRaises(CustodyError): reader(name, cap)
            self.assertEqual(fs.opens, [])

    def test_directory_file_and_reopened_identity_changes_refuse_with_archived_receipt(self):
        fs = FinalFilesystem(); fs.change_reopened = True
        reader, fs, receipts = self.make_reader(fs)
        with self.assertRaises(CustodyError): reader("held-final.json", 16384)
        entry = next(value for label, value in receipts if label == "case-read")
        self.assertEqual(entry["before"][1], 80)
        reopened = next(row["value"] for row in entry["identities"]
                        if row["label"] == "file-reopened")
        self.assertEqual(reopened[1], 81)
        self.assertIn("identity/content changed", entry["refusal"])
        self.assertEqual(fs.closed, [31, 30])

        fs = FinalFilesystem(); fs.oversize_name = "held-retained.json"
        fs.oversize_size = 33554433
        reader, fs, receipts = self.make_reader(fs)
        with self.assertRaises(CustodyError): reader("held-retained.json", 33554432)
        self.assertEqual(len(fs.opens), 1)
        self.assertIn("file kind/bound", next(value for label, value in receipts
                                               if label == "case-read")["refusal"])

    def test_deadline_expiry_preserves_raw_read_and_refusal(self):
        reader, fs, receipts = self.make_reader()
        reader.deadline_ns = reader.last_ns
        with self.assertRaises(CustodyError): reader("held-final.json", 16384)
        entry = next(value for label, value in receipts if label == "case-read")
        self.assertTrue(entry["refusal"])
        self.assertEqual(fs.opens, [])


if __name__ == "__main__":
    unittest.main()
