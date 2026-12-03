"""Fake-only sampled observer identity and custody regressions."""

import json
import unittest

from d16_runtime.pid_trace_host import Refusal
from d16_runtime.pid_trace_observer import Observer, PS


BOOT = "34b11da5-8cfc-4f92-a0c0-ae2720af621a"
OTHER_BOOT = "44b11da5-8cfc-4f92-a0c0-ae2720af621a"
PATHS = dict(target="/private/tmp/case/target", lease="/private/tmp/case/lease")


class FakeIO:
    def __init__(self):
        self.config = {"kernel_reader": "/fake/kernel-reader"}
        self.registry = {"helper": dict(pid=456, argv=("helper",)),
                         "trace": dict(pid=500, argv=("trace",))}
        self.raw = {"helper_stdout": json.dumps(dict(
            probe="prepared", pid=456, fds=dict(A=3, B=4, C=5, L=6)
        )).encode() + b"\n"}
        self.calls = []
        self.census = b"1 0 0 /sbin/launchd\n456 1 503 /usr/bin/python3\n"
        self.statuses = {"helper": None, "trace": None}
        self.metadata_records = {}

    def waits(self):
        return dict(self.statuses, **self.metadata_records)

    def metadata(self, argv, _deadline):
        self.calls.append(tuple(argv))
        if tuple(argv) == PS:
            return self.census
        raise AssertionError("unexpected fake metadata command")


def exact(pid, *, boot=BOOT):
    return dict(pid=pid, parent=0 if pid == 1 else 1 if pid == 456 else 456,
                uid=0 if pid == 1 else 503, status=2, start_seconds=100 + pid,
                start_microseconds=123, boot=boot)


class ObserverTests(unittest.TestCase):
    def test_missing_exact_reader_refuses_before_metadata_effects(self):
        io = FakeIO()
        observer = Observer(PATHS, helper_path="/usr/bin/python3")
        with self.assertRaises(Refusal):
            observer(io, "before", 10.0)
        self.assertEqual(io.calls, [])

    def test_boot_bookend_change_refuses_sample(self):
        io = FakeIO()
        calls = []

        def reader(_io, pid, _deadline):
            calls.append(pid)
            return exact(pid, boot=BOOT if len(calls) == 1 else OTHER_BOOT)

        observer = Observer(PATHS, exactrecord_reader=reader,
                            inventory_reader=lambda *_args: {},
                            helper_path="/usr/bin/python3")
        with self.assertRaises(Refusal):
            observer(io, "before", 10.0)
        self.assertEqual(io.calls, [PS])

    def test_failed_root_tracer_identity_remains_unresolved_candidate(self):
        io = FakeIO()
        observer = Observer(PATHS, exactrecord_reader=lambda *_args: (_ for _ in ()).throw(
            Refusal("unknown exact identity")))
        rows = [dict(pid=500, ppid=456, uid=0, comm="/usr/bin/sudo")]
        with self.assertRaises(Refusal):
            observer._discover(io, rows, 10.0)
        self.assertEqual(observer.candidates[500], dict(
            pid=500, ppid=456, uid=0, comm="/usr/bin/sudo", unresolved=True))
        self.assertTrue(observer.unknown_chain)

    def test_relative_tracer_descendant_remains_unresolved_candidate(self):
        io = FakeIO()
        io.census = (b"1 0 0 /sbin/launchd\n456 1 503 /usr/bin/python3\n"
                     b"500 456 0 /usr/bin/sudo\n501 500 0 fs_usage\n")
        calls = []

        def reader(_io, pid, _deadline):
            calls.append(pid)
            value = exact(pid)
            if pid >= 500:
                value["uid"] = 0
            if pid == 501:
                value["parent"] = 500
            return value

        observer = Observer(PATHS, exactrecord_reader=reader,
                            inventory_reader=lambda *_args: {},
                            helper_path="/usr/bin/python3")
        with self.assertRaises(Refusal):
            observer._discover(io, [
                dict(pid=500, ppid=456, uid=0, comm="/usr/bin/sudo"),
                dict(pid=501, ppid=500, uid=0, comm="fs_usage"),
            ], 10.0)
        self.assertEqual(observer.candidates[501], dict(
            pid=501, ppid=500, uid=0, comm="fs_usage", unresolved=True))
        self.assertTrue(observer.unknown_chain)
        self.assertNotIn(501, calls)

    def test_relative_reused_helper_pid_stays_present_and_refuses(self):
        io = FakeIO()
        io.census = b"1 0 0 /sbin/launchd\n456 1 503 python3\n"
        observer = Observer(PATHS, exactrecord_reader=lambda _io, pid, _deadline: exact(pid),
                            inventory_reader=lambda *_args: {},
                            helper_path="/usr/bin/python3")
        observer.helper = dict(pid=456, ppid=1, uid=503, birth=[556, 123],
                               boot=BOOT, path="/usr/bin/python3")
        with self.assertRaisesRegex(Refusal, "exact_identity_mismatch"):
            observer(io, "after", 10.0)
        self.assertEqual(observer.helper["pid"], 456)
        self.assertIsNone(io.waits()["helper"])

    def test_exact_helper_admits_with_unrelated_relative_label(self):
        io = FakeIO()
        io.census += b"700 1 502 worker label with spaces\n"
        observer = Observer(PATHS, exactrecord_reader=lambda _io, pid, _deadline: exact(pid),
                            helper_path="/usr/bin/python3")
        rows = observer._census(io, 10.0)
        helper = next(row for row in rows if row["pid"] == 456)
        self.assertEqual(next(row for row in rows if row["pid"] == 700)["comm"],
                         "worker label with spaces")
        self.assertEqual(observer._record(io, helper, 10.0, path="/usr/bin/python3")["path"],
                         "/usr/bin/python3")

    def test_absolute_helper_with_trailing_space_does_not_match_exact_path(self):
        io = FakeIO()
        observer = Observer(PATHS, exactrecord_reader=lambda _io, pid, _deadline: exact(pid),
                            helper_path="/usr/bin/python3")
        row = dict(pid=456, ppid=1, uid=503, comm="/usr/bin/python3 ")
        with self.assertRaises(Refusal):
            observer._record(io, row, 10.0, path="/usr/bin/python3")

    def test_missing_original_helper_refuses(self):
        io = FakeIO()
        io.registry.pop("helper")
        observer = Observer(PATHS, exactrecord_reader=lambda *_args: exact(1),
                            inventory_reader=lambda *_args: {},
                            helper_path="/usr/bin/python3")
        with self.assertRaises(Refusal):
            observer(io, "after", 10.0)

    def test_census_absence_is_reported_separately_from_original_wait(self):
        io = FakeIO()
        io.census = b"1 0 0 /sbin/launchd\n"
        observer = Observer(PATHS, exactrecord_reader=lambda _io, pid, _deadline: exact(pid),
                            inventory_reader=lambda *_args: {},
                            helper_path="/usr/bin/python3")
        observer.boot = BOOT
        observer.helper = dict(pid=456, ppid=1, uid=503, birth=[556, 123],
                               boot=BOOT, path="/usr/bin/python3")
        result = observer(io, "after", 10.0)
        self.assertEqual(result["helper_absent"], observer.helper)
        self.assertIsNone(io.waits()["helper"])

    def test_tracer_ancestry_change_during_exact_bookends_remains_unknown(self):
        class RacingIO(FakeIO):
            def __init__(self):
                super().__init__()
                self.census = (b"1 0 0 /sbin/launchd\n456 1 503 /usr/bin/python3\n"
                               b"500 456 0 /usr/bin/sudo\n501 500 0 /usr/bin/fs_usage\n")
                self.ps_calls = 0

            def metadata(self, argv, deadline):
                value = super().metadata(argv, deadline)
                if tuple(argv) == PS:
                    self.ps_calls += 1
                    if self.ps_calls == 3:
                        return value.replace(b"501 500", b"501 999")
                return value

        io = RacingIO()

        def reader(_io, pid, _deadline):
            value = exact(pid)
            if pid >= 500:
                value["uid"] = 0
            if pid == 501:
                value["parent"] = 500
            return value

        observer = Observer(PATHS, exactrecord_reader=reader,
                            inventory_reader=lambda *_args: {},
                            helper_path="/usr/bin/python3")
        rows = [dict(pid=500, ppid=456, uid=0, comm="/usr/bin/sudo"),
                dict(pid=501, ppid=500, uid=0, comm="/usr/bin/fs_usage")]
        with self.assertRaises(Refusal):
            observer._discover(io, rows, 10.0)
        self.assertTrue(observer.unknown_chain)
        self.assertEqual(set(observer.candidates), {500, 501})
        self.assertIsNone(observer.chain)

    def test_changed_absolute_tracer_label_refuses_identity_bookend(self):
        io = FakeIO()
        io.census += b"500 456 0 /usr/bin/sudo\n"
        original_metadata = io.metadata
        calls = 0

        def changing_metadata(argv, deadline):
            nonlocal calls
            if tuple(argv) == PS:
                calls += 1
                if calls == 1:
                    io.census = io.census.replace(b"/usr/bin/sudo\n",
                                                  b"/usr/bin/sudo-renamed\n")
            return original_metadata(argv, deadline)

        io.metadata = changing_metadata

        def identity_reader(_io, pid, _deadline):
            value = exact(pid)
            if pid == 500:
                value["uid"] = 0
            return value

        observer = Observer(PATHS, exactrecord_reader=identity_reader,
                            helper_path="/usr/bin/python3")
        row = dict(pid=500, ppid=456, uid=0, comm="/usr/bin/sudo")
        with self.assertRaisesRegex(Refusal, "observer_process_path_bookend"):
            observer._identity(io, row, 10.0)


if __name__ == "__main__":
    unittest.main()
