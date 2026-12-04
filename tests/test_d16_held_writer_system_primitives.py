"""Injected unit tests for native wait and private case receipt ports."""

import errno
import os
import stat
import signal
import subprocess
import unittest
from types import SimpleNamespace
from unittest import mock

from d16_runtime import held_writer_native_wait as native_wait_module
from d16_runtime.held_writer_native_wait import NativeWait
from d16_runtime.held_writer_case_reader import CaseReader
from d16_runtime.policy import CustodyError


class Original:
    def __init__(self, pid=42):
        self.pid = pid
        self.stdin, self.stdout, self.stderr = object(), object(), object()
        self.returncode = None


class NativeWaitTests(unittest.TestCase):
    def make_wait(self, results=(), *, now=None, park=None, recorder=None, child=None):
        child = Original() if child is None else child
        queue = list(results)
        calls, parks, receipts = [], [], []
        ticks = iter(now if now is not None and not callable(now)
                     else [100, 100, 100, 100, 100])

        def waitpid(pid, options):
            calls.append((pid, options))
            result = queue.pop(0)
            if isinstance(result, BaseException): raise result
            return result

        def clock(): return now() if callable(now) else next(ticks)
        def pause(delay):
            parks.append(delay)
            if park is not None: park(delay)

        waiter = NativeWait(child, original_type=Original, waitpid=waitpid,
            now_ns=clock, park=pause,
            recorder=(lambda kind, value: receipts.append((kind, value)))
                     if recorder is None else recorder)
        return waiter, child, calls, parks, receipts, queue

    def test_pending_then_matching_reap_is_the_only_returncode_source(self):
        waiter, child, calls, parks, receipts, _ = self.make_wait(
            [(0, 0), (42, 0)])
        self.assertIsNone(waiter.poll())
        self.assertIsNone(child.returncode)
        self.assertEqual(waiter.poll(), 0)
        self.assertEqual(child.returncode, 0)
        self.assertEqual(waiter.returncode, 0)
        self.assertEqual(calls, [(42, os.WNOHANG), (42, os.WNOHANG)])
        self.assertEqual(parks, [])
        self.assertEqual(receipts[-1][0], "native-wait")
        self.assertEqual(receipts[-1][1]["raw"], (42, 0))

    def test_finite_wait_parks_in_bounded_steps_and_times_out_only_after_pending(self):
        clock_values = [1_000_000_000]
        def now(): return clock_values[0]
        def park(delay): clock_values[0] += int(delay * 1_000_000_000)
        waiter, _child, calls, parks, receipts, _ = self.make_wait(
            [(0, 0), (0, 0), (42, 0)], now=now, park=park)
        self.assertEqual(waiter.wait(0.125), 0)
        self.assertGreaterEqual(len(parks), 1)
        self.assertTrue(all(0 < step <= 0.05 for step in parks))
        self.assertEqual(len(calls), 3)
        self.assertEqual(receipts[-1][0], "native-wait")

        waiter, _child, calls, parks, receipts, _ = self.make_wait([(0, 0)])
        with self.assertRaises(subprocess.TimeoutExpired): waiter.wait(0)
        self.assertEqual(calls, [(42, os.WNOHANG)])
        self.assertEqual(parks, [])
        self.assertEqual(waiter.raw_result, (0, 0))
        self.assertIsNone(waiter.original.returncode)

    def test_timeout_shape_and_bounds_refuse_stickily_without_waiting(self):
        for timeout in (True, None, -1, float("inf"), float("nan"), 10**400):
            with self.subTest(timeout=repr(timeout)[:40]):
                waiter, _child, calls, _parks, _receipts, _queue = self.make_wait([])
                with self.assertRaises(CustodyError) as first:
                    waiter.wait(timeout)
                with self.assertRaises(CustodyError) as second:
                    waiter.poll()
                self.assertIs(first.exception, second.exception)
                self.assertEqual(calls, [])

    def test_echild_mismatched_pid_malformed_status_and_decode_failure_latch(self):
        bad_results = [ChildProcessError(errno.ECHILD, "no child"), (43, 0),
                       (42, -1), (42, 65536), (True, 0), [42, 0]]
        for raw in bad_results:
            with self.subTest(raw=raw):
                waiter, child, calls, _parks, receipts, _ = self.make_wait([raw])
                with self.assertRaises(CustodyError) as first: waiter.poll()
                with self.assertRaises(CustodyError) as second: waiter.wait(0)
                self.assertIs(first.exception, second.exception)
                self.assertEqual(child.returncode, None)
                self.assertEqual(len(calls), 1)
                self.assertEqual(receipts[-1][0], "native-wait-refusal")
                self.assertEqual(sum(kind == "native-wait-refusal" for kind, _ in receipts), 1)

        waiter, child, calls, _parks, receipts, _ = self.make_wait([(42, 0)])
        with mock.patch.object(native_wait_module.os, "waitstatus_to_exitcode",
                               side_effect=ValueError("bad wait status")):
            with self.assertRaises(CustodyError): waiter.poll()
        self.assertIsNone(child.returncode)
        with self.assertRaises(CustodyError): waiter.poll()
        self.assertEqual(len(calls), 1)
        self.assertEqual(receipts[-1][0], "native-wait-refusal")

    def test_signal_exit_and_receipt_failure_preserve_reap_without_refusal_flood(self):
        signal_status = int(signal.SIGTERM)
        waiter, child, calls, _parks, receipts, _ = self.make_wait([(42, signal_status)])
        self.assertEqual(waiter.poll(), -signal.SIGTERM)
        self.assertEqual(child.returncode, -signal.SIGTERM)
        self.assertEqual(calls, [(42, os.WNOHANG)])

        records = []
        def fail_success_record(kind, value):
            records.append((kind, value))
            if kind == "native-wait": raise OSError("receipt write failed")
        waiter, child, calls, _parks, _receipts, _ = self.make_wait(
            [(42, 0)], recorder=fail_success_record)
        with self.assertRaises(CustodyError) as first: waiter.poll()
        self.assertEqual(child.returncode, 0)
        self.assertEqual(waiter.raw_result, (42, 0))
        self.assertEqual(waiter.returncode, 0)
        with self.assertRaises(CustodyError) as second: waiter.poll()
        self.assertIs(first.exception, second.exception)
        self.assertEqual(calls, [(42, os.WNOHANG)])
        self.assertEqual([kind for kind, _ in records],
                         ["native-wait", "native-wait-refusal"])

    def test_external_unowned_returncode_refuses_without_native_wait(self):
        child = Original()
        waiter, _child, calls, _parks, receipts, _ = self.make_wait([], child=child)
        child.returncode = 12
        with self.assertRaises(CustodyError) as first: waiter.poll()
        with self.assertRaises(CustodyError) as second: waiter.wait(.1)
        self.assertIs(first.exception, second.exception)
        self.assertEqual(calls, [])
        self.assertEqual([kind for kind, _ in receipts], ["native-wait-refusal"])

    def test_interruptions_keep_identity_and_do_not_repeat_wait_or_recorder_effects(self):
        for interruption in (KeyboardInterrupt("stop"), SystemExit(7)):
            with self.subTest(interruption=type(interruption).__name__):
                waiter, _child, calls, _parks, receipts, _ = self.make_wait([interruption])
                with self.assertRaises(type(interruption)) as first: waiter.poll()
                with self.assertRaises(type(interruption)) as second: waiter.poll()
                self.assertIs(first.exception, interruption)
                self.assertIs(second.exception, interruption)
                self.assertEqual(calls, [(42, os.WNOHANG)])
                self.assertEqual(receipts, [])

        for interruption in (KeyboardInterrupt("record stop"), SystemExit(8)):
            records = []
            def interrupt_success_record(kind, value):
                records.append((kind, value))
                if kind == "native-wait": raise interruption
            waiter, child, calls, _parks, _receipts, _ = self.make_wait(
                [(42, 0)], recorder=interrupt_success_record)
            with self.assertRaises(type(interruption)) as first: waiter.poll()
            with self.assertRaises(type(interruption)) as second: waiter.poll()
            self.assertIs(first.exception, interruption)
            self.assertIs(second.exception, interruption)
            self.assertEqual(child.returncode, 0)
            self.assertEqual(waiter.raw_result, (42, 0))
            self.assertEqual(calls, [(42, os.WNOHANG)])
            self.assertEqual([kind for kind, _ in records], ["native-wait"])

    def test_clock_park_and_original_identity_failures_are_sticky(self):
        waiter, _child, calls, _parks, _receipts, _ = self.make_wait(
            [(0, 0)], now=[20, 19])
        with self.assertRaises(CustodyError): waiter.wait(1)
        with self.assertRaises(CustodyError): waiter.poll()
        self.assertEqual(len(calls), 1)

        waiter, _child, calls, _parks, _receipts, _ = self.make_wait(
            [(0, 0)], now=[10, 10], park=lambda _d: (_ for _ in ()).throw(OSError("park")))
        with self.assertRaises(CustodyError): waiter.wait(1)
        with self.assertRaises(CustodyError): waiter.poll()
        self.assertEqual(len(calls), 1)

        waiter, child, calls, _parks, _receipts, _ = self.make_wait([(42, 0)])
        child.pid = 43
        with self.assertRaises(CustodyError): waiter.poll()
        self.assertEqual(calls, [])
        self.assertIsNone(child.returncode)


class FakeFilesystem:
    def __init__(self, data=b"receipt", *, cap=None):
        self.data = data
        self.cap = cap
        self.calls, self.opens, self.closed = [], [], []
        self.next_fd = 50
        self.read_offset = {}
        self.file_stats = {}
        self.mutate_file_at = None
        self.mutate_same_size_at = None
        self.replace_named_file = False
        self.over_return = False
        self.read_error = None
        self.close_error = None
        self.close_errors = {}
        self.directory = self.stat(1, 100, stat.S_IFDIR | 0o700, 0, uid=503)

    @staticmethod
    def stat(device, inode, mode, size, uid=503):
        return SimpleNamespace(st_dev=device, st_ino=inode, st_mode=mode,
                               st_size=size, st_uid=uid, st_nlink=1,
                               st_mtime_ns=100, st_ctime_ns=200)

    def fstat(self, fd):
        self.calls.append(("fstat", fd))
        if fd == 7: return self.directory
        if fd in self.file_stats:
            count = self.calls.count(("fstat", fd))
            if self.mutate_file_at == count:
                return self.stat(1, 201, stat.S_IFREG | 0o600, len(self.data))
            if self.mutate_same_size_at == count:
                changed = self.stat(1, 200, stat.S_IFREG | 0o600, len(self.data))
                changed.st_mtime_ns += 1
                changed.st_ctime_ns += 1
                return changed
            return self.file_stats[fd]
        raise OSError("unknown descriptor")

    def open(self, name, flags, *, dir_fd):
        self.calls.append(("open", name, flags, dir_fd))
        self.opens.append((name, flags, dir_fd))
        if dir_fd != 7: raise OSError("wrong directory")
        fd = self.next_fd
        self.next_fd += 1
        inode = 201 if self.replace_named_file and len(self.opens) == 2 else 200
        self.file_stats[fd] = self.stat(1, inode, stat.S_IFREG | 0o600,
                                        len(self.data))
        self.read_offset[fd] = 0
        return fd

    def read(self, fd, count):
        self.calls.append(("read", fd, count))
        if self.read_error is not None: raise self.read_error
        if self.cap is not None and count > self.cap + 1: count = self.cap + 1
        offset = self.read_offset[fd]
        chunk = self.data[offset:offset + count]
        self.read_offset[fd] += len(chunk)
        if self.over_return and chunk:
            chunk += b"!" * (count + 1 - len(chunk))
        return chunk

    def close(self, fd):
        self.calls.append(("close", fd))
        self.closed.append(fd)
        if fd in self.close_errors: raise self.close_errors[fd]
        if self.close_error is not None: raise self.close_error


class CaseReaderTests(unittest.TestCase):
    def make_reader(self, fs=None, *, ticks=None, deadline=100, recorder=None):
        fs = FakeFilesystem() if fs is None else fs
        clock_values = iter(ticks if ticks is not None else range(1, 129))
        receipts = []
        reader = CaseReader(7, expected_directory=dict(device=1, inode=100, uid=503,
            mode=stat.S_IFDIR | 0o700), deadline_ns=deadline, filesystem=fs,
            now_ns=lambda: next(clock_values),
            recorder=(lambda kind, value: receipts.append((kind, value)))
                     if recorder is None else recorder)
        return reader, fs, receipts

    def test_fixed_no_follow_stable_read_returns_exact_projection_and_raw_receipt(self):
        reader, fs, receipts = self.make_reader()
        result = reader("held-ready.json", 32)
        self.assertEqual(result, dict(data=b"receipt", device=1, inode=200, kind="regular"))
        self.assertEqual(set(result), {"data", "device", "inode", "kind"})
        directory_receipt = next(value for kind, value in receipts if kind == "case-directory")
        self.assertEqual(directory_receipt["expected_directory"], {
            "device": 1, "inode": 100, "uid": 503, "mode": stat.S_IFDIR | 0o700})
        self.assertEqual(directory_receipt["actual_directory"], directory_receipt["expected_directory"])
        self.assertEqual(len(fs.opens), 2)
        for name, flags, directory_fd in fs.opens:
            self.assertEqual(name, "held-ready.json")
            self.assertEqual(directory_fd, 7)
            self.assertTrue(flags & os.O_NOFOLLOW)
            self.assertTrue(flags & os.O_CLOEXEC)
            self.assertTrue(flags & os.O_NONBLOCK)
        read_receipt = next(value for kind, value in receipts if kind == "case-read")
        self.assertEqual(read_receipt["data"], b"receipt")
        self.assertIn("before", read_receipt)
        self.assertIn("after", read_receipt)
        clocks = read_receipt["clocks"]
        clock_values = [entry["ns"] for entry in clocks]
        self.assertEqual(clock_values, sorted(clock_values))
        self.assertEqual(len(clock_values), len(set(clock_values)))
        labels = {entry["label"] for entry in clocks}
        for stage in ("file-before", "file-after", "file-reopened",
                      "directory-before", "directory-after"):
            self.assertIn(stage + "-before-stat", labels)
            self.assertIn(stage + "-after-stat", labels)
        identity_labels = {entry["label"] for entry in read_receipt["identities"]}
        self.assertTrue({"directory-before", "file-before", "file-after",
                         "file-reopened", "directory-after"} <= identity_labels)
        identity = next(entry["value"] for entry in read_receipt["identities"]
                        if entry["label"] == "file-before")
        self.assertEqual(identity, (1, 200, stat.S_IFREG | 0o600, 7, 503, 1, 100, 200))
        self.assertEqual(fs.closed, [51, 50])

    def test_only_two_names_and_bounded_cap_are_admitted(self):
        for name in ("held-final.json", "../held-ready.json", "other", None):
            with self.subTest(name=name):
                reader, fs, receipts = self.make_reader()
                with self.assertRaises(CustodyError): reader(name)
                self.assertEqual(fs.opens, [])
                self.assertEqual(receipts[-1][0], "case-read")
                self.assertIsNotNone(receipts[-1][1]["refusal"])

        for cap in (True, 0, -1, 16385, 1.5):
            reader, fs, _ = self.make_reader()
            with self.assertRaises(CustodyError): reader("held-init.raw", cap)
            self.assertEqual(fs.opens, [])

        reader, fs, _ = self.make_reader(FakeFilesystem(data=b"x" * 8))
        with self.assertRaises(CustodyError): reader("held-init.raw", 4)
        self.assertEqual(len(fs.opens), 1)
        self.assertEqual(fs.closed, [50])

    def test_directory_and_file_identity_mutations_refuse_and_preserve_receipt(self):
        fs = FakeFilesystem()
        fs.mutate_file_at = 2
        reader, fs, receipts = self.make_reader(fs)
        with self.assertRaises(CustodyError): reader("held-ready.json", 32)
        self.assertIsNotNone(receipts[-1][1]["refusal"])

        fs = FakeFilesystem()
        fs.mutate_same_size_at = 2
        reader, fs, receipts = self.make_reader(fs)
        with self.assertRaises(CustodyError): reader("held-ready.json", 32)
        self.assertIsNotNone(receipts[-1][1]["refusal"])
        self.assertEqual(receipts[-1][1]["before"][:4], receipts[-1][1]["after"][:4])
        self.assertNotEqual(receipts[-1][1]["before"][6:], receipts[-1][1]["after"][6:])

        fs = FakeFilesystem()
        fs.replace_named_file = True
        reader, fs, receipts = self.make_reader(fs)
        with self.assertRaises(CustodyError): reader("held-ready.json", 32)
        read_receipt = next(value for kind, value in receipts if kind == "case-read")
        self.assertNotEqual(read_receipt["before"],
                            next(row["value"] for row in read_receipt["identities"]
                                 if row["label"] == "file-reopened"))
        self.assertEqual(fs.closed, [51, 50])

        fs = FakeFilesystem()
        reader, fs, receipts = self.make_reader(fs)
        fs.directory = FakeFilesystem.stat(1, 101, stat.S_IFDIR | 0o700, 0)
        with self.assertRaises(CustodyError): reader("held-ready.json", 32)
        self.assertIsNotNone(next(value for kind, value in receipts if kind == "case-read")["refusal"])

    def test_read_overreturn_is_bounded_and_recorded(self):
        fs = FakeFilesystem(data=b"receipt")
        fs.over_return = True
        reader, fs, receipts = self.make_reader(fs)
        with self.assertRaises(CustodyError): reader("held-init.raw", 8)
        read_receipt = next(value for kind, value in receipts if kind == "case-read")
        self.assertEqual(read_receipt["data"], b"receipt!!")
        self.assertEqual(read_receipt["refusal"], "case read exceeded request")
        self.assertEqual(fs.closed, [50])

    def test_read_interruption_is_preserved_when_descriptor_close_also_fails(self):
        interruption = KeyboardInterrupt("read interrupted")
        fs = FakeFilesystem()
        fs.read_error = interruption
        fs.close_error = OSError("close failed")
        reader, fs, receipts = self.make_reader(fs)
        with self.assertRaises(KeyboardInterrupt) as caught:
            reader("held-ready.json", 32)
        self.assertIs(caught.exception, interruption)
        self.assertEqual(fs.closed, [50])
        self.assertFalse(any(kind.startswith("case-read") for kind, _ in receipts))

    def test_handled_caller_interruption_does_not_hide_reads_or_close_refusals(self):
        try:
            raise KeyboardInterrupt("caller already handling")
        except KeyboardInterrupt:
            reader, fs, receipts = self.make_reader()
            result = reader("held-ready.json", 32)
            self.assertEqual(result["data"], b"receipt")
            names = [kind for kind, _ in receipts]
            self.assertIn("case-directory", names)
            self.assertIn("case-directory-superseding", names)
            self.assertIn("case-read", names)
            self.assertIn("case-read-superseding", names)

        for fd in (50, 51):
            with self.subTest(close_fd=fd):
                try:
                    raise KeyboardInterrupt("caller still handling")
                except KeyboardInterrupt:
                    fs = FakeFilesystem()
                    fs.close_errors[fd] = OSError("injected close failure")
                    reader, fs, receipts = self.make_reader(fs)
                    with self.assertRaisesRegex(OSError, "injected close"):
                        reader("held-ready.json", 32)
                    names = [kind for kind, _ in receipts]
                    self.assertIn("case-read", names)
                    read_receipt = next(value for kind, value in receipts
                                        if kind == "case-read")
                    self.assertIn("close", read_receipt["refusal"])
                    self.assertNotIn("case-read-superseding", names)

    def test_post_archive_timestamp_and_audit_failures_get_separate_superseding_receipts(self):
        holder, records = {}, []
        def timestamp_recorder(kind, value):
            records.append((kind, value))
            if kind == "case-read-superseding":
                holder["reader"].deadline_ns = value["clocks"][-1]["ns"]
        reader, _fs, _receipts = self.make_reader(recorder=timestamp_recorder)
        holder["reader"] = reader
        with self.assertRaises(CustodyError): reader("held-ready.json", 32)
        names = [kind for kind, _ in records]
        self.assertIn("case-read-superseding", names)
        self.assertIn("case-read-refusal-superseding", names)
        self.assertTrue(records[names.index("case-read-refusal-superseding")][1]["refusal"])

        records = []
        def audit_recorder(kind, value):
            records.append((kind, value))
            if kind == "case-read-superseding": raise OSError("audit failed")
        reader, _fs, _receipts = self.make_reader(recorder=audit_recorder)
        with self.assertRaises(OSError): reader("held-ready.json", 32)
        names = [kind for kind, _ in records]
        self.assertIn("case-read-refusal-superseding", names)
        self.assertEqual(records[-1][1]["refusal"], "audit failed")

    def test_ordinary_refusal_recorder_failure_is_attempted_once(self):
        records = []
        def fail_refusal_archive(kind, value):
            records.append((kind, value))
            if kind == "case-read": raise OSError("refusal archive unavailable")
        reader, _fs, _receipts = self.make_reader(recorder=fail_refusal_archive)
        with self.assertRaisesRegex(OSError, "refusal archive unavailable"):
            reader("held-final.json")
        self.assertEqual([kind for kind, _ in records].count("case-read"), 1)
        self.assertNotIn("case-read-superseding", [kind for kind, _ in records])

    def test_deadline_or_nonmonotone_clock_refusal_is_recorded(self):
        reader, fs, receipts = self.make_reader(ticks=[1, 2, 3, 4, 5] + [5] * 128)
        reader.deadline_ns = 4
        with self.assertRaises(CustodyError): reader("held-ready.json", 16)
        self.assertIsNotNone(next(value for kind, value in receipts if kind == "case-read")["refusal"])
        self.assertEqual(fs.opens, [])

        reader, fs, receipts = self.make_reader(ticks=[1, 2, 3, 4, 3] + [5] * 128)
        with self.assertRaises(CustodyError): reader("held-ready.json", 16)
        self.assertEqual(fs.opens, [])
        self.assertIsNotNone(next(value for kind, value in receipts if kind == "case-read")["refusal"])


if __name__ == "__main__":
    unittest.main()
