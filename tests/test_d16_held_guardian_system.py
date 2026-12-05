"""Mock-only tests for the held guardian's system bridge and receipts."""

import base64
import json
import math
import unittest
import errno
import hashlib
import os
import stat
from pathlib import Path
from types import MappingProxyType, SimpleNamespace
from unittest import mock

from d16_runtime import held_guardian_system as system
from d16_runtime import held_guardian_system_core as guardian_core
from d16_runtime import held_guardian_system_receipts as receipts
from d16_runtime import held_guardian_host as host_module
from d16_runtime.held_guardian_receipts import Input
from d16_runtime.held_guardian_host import Host
from d16_runtime.policy import CustodyError

PARENT_IDENTITY = {"pid": 77, "parent": 1, "uid": 503, "status": 2,
                   "start_seconds": 8, "start_microseconds": 9, "boot": "boot-a"}


class MemoryReceiptOS:
    O_RDONLY, O_WRONLY, O_CREAT, O_EXCL = os.O_RDONLY, os.O_WRONLY, os.O_CREAT, os.O_EXCL
    O_DIRECTORY, O_NOFOLLOW = os.O_DIRECTORY, os.O_NOFOLLOW

    def __init__(self, *, bad_case=False, changed_after_open=False, writes=None):
        self.case_info = self.info(10 if not bad_case else 99)
        self.recorder_info = self.info(20)
        self.fds = {101: self.case_info, 102: self.recorder_info}
        self.paths = {"/case": self.case_info, "/recorder": self.recorder_info}
        self.open_calls, self.closed, self.file_data = [], [], {}
        self.next_fd, self.changed_after_open = 200, changed_after_open
        self.write_script = list(writes or [])

    @staticmethod
    def info(inode):
        return SimpleNamespace(st_dev=1, st_ino=inode, st_uid=503, st_mode=stat.S_IFDIR | 0o700)

    def open(self, path, flags, mode=None, *, dir_fd=None):
        self.open_calls.append((path, flags, mode, dir_fd))
        if dir_fd is None:
            return 101 if path == "/case" else 102
        self.next_fd += 1
        self.file_data[self.next_fd] = bytearray()
        return self.next_fd

    def fstat(self, fd): return self.fds.get(fd, SimpleNamespace(st_mode=stat.S_IFREG | 0o600))

    def stat(self, path, *, follow_symlinks, dir_fd=None):
        if dir_fd is None:
            return self.paths[path]
        if self.changed_after_open:
            return self.info(99)
        raise FileNotFoundError(path)

    def fchmod(self, fd, mode): self.mode = (fd, mode)
    def write(self, fd, data):
        if self.write_script:
            outcome = self.write_script.pop(0)
            if isinstance(outcome, BaseException): raise outcome
            count = min(outcome, len(data))
        else:
            count = len(data)
        self.file_data.setdefault(fd, bytearray()).extend(data[:count])
        return count
    def fsync(self, _fd): pass
    def close(self, fd): self.closed.append(fd)


class ReceiptCodecTests(unittest.TestCase):
    def test_codec_keeps_bytes_and_integer_key_maps_unambiguous(self):
        raw = receipts.encode({"payload": b"\x00\xff", "map": {9: "nine", -2: b"x"}})
        self.assertEqual(json.loads(raw), {
            "map": {"$intmap": [[-2, {"$bytes": base64.b64encode(b"x").decode("ascii")}],
                                  [9, "nine"]]},
            "payload": {"$bytes": base64.b64encode(b"\x00\xff").decode("ascii")},
        })
        self.assertTrue(raw.endswith(b"\n"))

    def test_codec_accepts_read_only_text_mapping_and_sequence_order(self):
        value = MappingProxyType({"items": ("second", "first"), "ok": True})
        self.assertEqual(receipts.encode(value), b'{"items":["second","first"],"ok":true}\n')

    def test_codec_refuses_reserved_mixed_and_nonfinite_values(self):
        for value in ({"$bytes": "forged"}, {"x": 1, 2: "mixed"}, float("nan"),
                      math.inf, object()):
            with self.subTest(value=repr(value)):
                with self.assertRaises(CustodyError):
                    receipts.encode(value)

    def test_partial_journal_failure_latches_append_but_allows_final_receipts(self):
        class ReceiptOS:
            O_RDONLY, O_WRONLY, O_CREAT, O_EXCL = os.O_RDONLY, os.O_WRONLY, os.O_CREAT, os.O_EXCL
            O_DIRECTORY, O_NOFOLLOW = os.O_DIRECTORY, os.O_NOFOLLOW
            def __init__(self):
                self.paths = {"case": ("/case", (1, 10)), "recorder": ("/recorder", (1, 20))}
                self.info = {101: self.dir_info(10), 102: self.dir_info(20)}
                self.names, self.write_calls, self.failed_journal = [], 0, False
                self.next_file = 200
            @staticmethod
            def dir_info(inode):
                return SimpleNamespace(st_dev=1, st_ino=inode, st_uid=503,
                                       st_mode=stat.S_IFDIR | 0o700)
            def open(self, path, flags, mode=None, *, dir_fd=None):
                if dir_fd is None:
                    self.names.append(("directory", path, flags))
                    return 101 if path == "/case" else 102
                self.names.append(("file", path, flags, mode, dir_fd))
                self.next_file += 1
                return self.next_file
            def fstat(self, fd): return self.info[fd]
            def stat(self, path, *, follow_symlinks):
                self.assert_nofollow = not follow_symlinks
                inode = 10 if path == "/case" else 20
                return self.dir_info(inode)
            def fchmod(self, fd, mode): self.chmod = (fd, mode)
            def write(self, fd, data):
                self.write_calls += 1
                if fd == 201 and not self.failed_journal:
                    self.failed_journal = True
                    return min(3, len(data))
                if fd == 201: raise OSError(errno.EIO, "injected partial journal failure")
                return len(data)
            def fsync(self, _fd): pass
            def close(self, _fd): pass

        os_api = ReceiptOS()
        case_identity = (1, 10, 503, stat.S_IFDIR | 0o700)
        recorder_identity = (1, 20, 503, stat.S_IFDIR | 0o700)
        store = receipts.ReceiptStore("/case", "/recorder", case_identity,
                                      recorder_identity, os_api=os_api, clock=lambda: 1.0)
        self.assertEqual(store.handles, {})  # Admission is deliberately separate.
        store.admit()
        with self.assertRaises(OSError): store.record("first", {"x": "y"}, 5.0)
        self.assertFalse(store.complete)
        writes_after_failure = os_api.write_calls
        with self.assertRaisesRegex(CustodyError, "journal.*incomplete|incomplete.*journal"):
            store.record("second", {"x": "z"}, 5.0)
        self.assertEqual(os_api.write_calls, writes_after_failure)

        effects = SimpleNamespace(recorder=store, stdout=object(),
                                  write=mock.Mock(side_effect=lambda _stream, data: len(data)))
        host = SimpleNamespace(fx=effects, spec={"nonce": "c" * 32},
            enrollment=SimpleNamespace(boot="boot-a"), retained_evidence=lambda: {"events": []})
        result = SimpleNamespace(reasons=("journal_incomplete",), qualification_candidate=True,
                                 return_allowed=True)
        self.assertFalse(system.publish(host, result, 5.0))
        effects.write.assert_called_once()
        names = [entry[1] for entry in os_api.names if entry[0] == "file"]
        self.assertEqual(names, ["guardian-events.jsonl", "held-retained.json", "held-final.json"])
        self.assertTrue(os_api.assert_nofollow)

    def test_exclusive_receipt_uses_pinned_directory_and_exclusive_nofollow_mode(self):
        os_api = MemoryReceiptOS()
        store = receipts.ReceiptStore("/case", "/recorder", (1, 10, 503, stat.S_IFDIR | 0o700),
            (1, 20, 503, stat.S_IFDIR | 0o700), os_api=os_api, clock=lambda: 1.0)
        store.admit()
        self.assertEqual(store.exclusive("case", "held-init.raw", b"entry", 4.0, 10),
                         hashlib.sha256(b"entry").hexdigest())
        opened = os_api.open_calls[-1]
        self.assertEqual(opened[0], "held-init.raw")
        self.assertEqual(opened[2:], (0o600, 101))
        self.assertTrue(opened[1] & os.O_CREAT)
        self.assertTrue(opened[1] & os.O_EXCL)
        self.assertTrue(opened[1] & os.O_NOFOLLOW)
        self.assertEqual(os_api.mode, (201, 0o600))
        self.assertEqual(bytes(os_api.file_data[201]), b"entry")

    def test_receipt_refuses_bad_directory_pin_cap_and_deadline(self):
        bad = MemoryReceiptOS(bad_case=True)
        store = receipts.ReceiptStore("/case", "/recorder", (1, 10, 503, stat.S_IFDIR | 0o700),
            (1, 20, 503, stat.S_IFDIR | 0o700), os_api=bad, clock=lambda: 1.0)
        with self.assertRaisesRegex(CustodyError, "directory pin"): store.admit()
        with self.assertRaisesRegex(CustodyError, "receipt size"):
            receipts.ReceiptStore("/case", "/recorder", (1, 10, 503, stat.S_IFDIR | 0o700),
                (1, 20, 503, stat.S_IFDIR | 0o700), os_api=MemoryReceiptOS(), clock=lambda: 1.0
                ).exclusive("case", "large", b"123", 4.0, 2)
        expired = receipts.ReceiptStore("/case", "/recorder", (1, 10, 503, stat.S_IFDIR | 0o700),
            (1, 20, 503, stat.S_IFDIR | 0o700), os_api=MemoryReceiptOS(), clock=lambda: 5.0)
        expired.admit()
        with self.assertRaisesRegex(CustodyError, "receipt deadline"):
            expired.exclusive("case", "late", b"x", 5.0, 4)
        self.assertFalse(any(call[0] == "late" for call in expired.os.open_calls))

    def test_partial_exclusive_write_that_reaches_deadline_preserves_without_retry(self):
        os_api = MemoryReceiptOS(writes=(2, 20))
        ticks = iter((1.0, 1.0, 4.0))
        store = receipts.ReceiptStore("/case", "/recorder", (1, 10, 503, stat.S_IFDIR | 0o700),
            (1, 20, 503, stat.S_IFDIR | 0o700), os_api=os_api, clock=lambda: next(ticks))
        store.admit()
        with self.assertRaisesRegex(CustodyError, "receipt deadline"):
            store.exclusive("case", "partial", b"abcdef", 3.0, 10)
        self.assertEqual(bytes(os_api.file_data[201]), b"ab")
        self.assertEqual(len([x for x in os_api.open_calls if x[0] == "partial"]), 1)

    def test_event_and_retained_receipt_size_caps_refuse_without_creating_artifacts(self):
        os_api = MemoryReceiptOS()
        store = receipts.ReceiptStore("/case", "/recorder", (1, 10, 503, stat.S_IFDIR | 0o700),
            (1, 20, 503, stat.S_IFDIR | 0o700), os_api=os_api, clock=lambda: 1.0)
        store.admit()
        store.events = 2048
        with self.assertRaisesRegex(CustodyError, "journal bound"):
            store.record("event", {}, 5.0)
        self.assertFalse(any(call[0] == "guardian-events.jsonl" for call in os_api.open_calls))
        store.complete, store.events, store.total = True, 0, 33554432
        with self.assertRaisesRegex(CustodyError, "journal bound"):
            store.record("event", {}, 5.0)
        with self.assertRaisesRegex(CustodyError, "receipt size"):
            store.exclusive("recorder", "held-retained.json", b"x" * (33554432 + 1),
                            5.0, 33554432)


class StateAbsentTests(unittest.TestCase):
    def adapter(self, outcomes):
        from pathlib import Path
        class Os:
            def __init__(self): self.closed = []
            def stat(self, _name, *, dir_fd, follow_symlinks):
                self.args = (dir_fd, follow_symlinks)
                result = outcomes.pop(0)
                if isinstance(result, BaseException): raise result
                return result
            def close(self, fd): self.closed.append(fd)
        os_api = Os()
        recorder = SimpleNamespace(paths={"case": Path("/case")}, _within=mock.Mock(),
                                   check=mock.Mock(), _open=mock.Mock(return_value=91))
        spec = {"base": Path("/case")}
        fx = system.SystemEffects(spec, recorder, os_api=os_api)
        return fx, recorder, os_api

    @staticmethod
    def directory(inode=3, mode=stat.S_IFDIR | 0o700, uid=503):
        return SimpleNamespace(st_dev=1, st_ino=inode, st_uid=uid, st_mode=mode)

    def test_state_absent_requires_stable_absence_or_stable_private_directory(self):
        fx, recorder, os_api = self.adapter([FileNotFoundError(), FileNotFoundError()])
        self.assertIs(fx.state_absent(fx.spec["base"], 5.0), True)
        recorder.check.assert_has_calls([mock.call("case"), mock.call("case")])
        self.assertEqual(os_api.args, (91, False))
        self.assertEqual(os_api.closed, [91])

        fx, _, _ = self.adapter([self.directory(), self.directory()])
        self.assertIs(fx.state_absent(fx.spec["base"], 5.0), False)

    def test_state_absent_refuses_unsafe_or_changing_entry_and_wrong_case(self):
        for outcomes in ([self.directory(mode=stat.S_IFLNK | 0o777), self.directory(mode=stat.S_IFLNK | 0o777)],
                         [FileNotFoundError(), self.directory()],
                         [self.directory(inode=3), self.directory(inode=4)]):
            with self.subTest(outcomes=outcomes):
                fx, _, os_api = self.adapter(list(outcomes))
                with self.assertRaises(CustodyError): fx.state_absent(fx.spec["base"], 5.0)
                self.assertEqual(os_api.closed, [91])
        fx, recorder, _ = self.adapter([FileNotFoundError(), FileNotFoundError()])
        with self.assertRaisesRegex(CustodyError, "case mismatch"):
            fx.state_absent(Path("/other"), 5.0)
        recorder._open.assert_not_called()


class FakeKernel:
    def __init__(self, *, extra=False, uid=503, parent=77):
        self.uid, self.parent = uid, parent
        self.blocking = []
        self.extra = extra
        self.infos = {fd: SimpleNamespace(st_dev=1, st_ino=fd, st_uid=uid,
                     st_mode=stat.S_IFIFO | 0o600) for fd in (0, 1, 2)}

    def getuid(self): return self.uid
    def geteuid(self): return self.uid
    def getgid(self): return 20
    def getegid(self): return 20
    def getgroups(self): return [20, 30]
    def getppid(self): return self.parent
    def fstat(self, fd):
        if fd in self.infos: return self.infos[fd]
        if fd == 3 and not self.extra: raise OSError(errno.EBADF, "closed scan fd")
        raise OSError(errno.EBADF, "missing fd")
    def listdir(self, _path): return ["0", "1", "2", "3"]
    def set_blocking(self, fd, value): self.blocking.append((fd, value))


class SystemEffectsTests(unittest.TestCase):
    def make_effects(self):
        spawned = []
        class Popen:
            def __init__(self, *args, **kwargs):
                spawned.append((args, kwargs))
                self.stdin, self.stdout, self.stderr = tuple(
                    SimpleNamespace(fileno=lambda n=n: n) for n in (10, 11, 12))
        os_api = SimpleNamespace(set_blocking=mock.Mock(), read=mock.Mock(return_value=b"x"),
                                 write=mock.Mock(return_value=1), getsid=lambda pid: pid + 100)
        from pathlib import Path
        spec = {"base": Path("/private"), "repo": Path("/private/repo"),
                "observer": Path("/private/observer"), "fake": Path("/private/fake"),
                "ctl": Path("/private/ctl"), "kernel_reader": Path("/private/kernel"),
                "nonce": "c" * 32}
        fx = system.SystemEffects(spec, object(), os_api=os_api, popen=Popen,
             select_fn=lambda r, w, x, t: (r, [], []), clock=lambda: 4.0,
             clock_ns=lambda: 4_000_000_000, pause=mock.Mock())
        return fx, spawned, os_api

    def test_spawn_uses_split_unbuffered_pipes_and_closes_ambient_fds(self):
        fx, spawned, _ = self.make_effects()
        argv = [str(fx.spec["observer"]), "--exact", "d16_observer_server", "--ignored",
                "--nocapture", "--test-threads=1"]
        env = {"PATH": "/usr/bin:/bin", "RUST_TEST_NOCAPTURE": "1"}
        child = fx.spawn(argv, env, fx.spec["base"])
        args, kwargs = spawned[0]
        self.assertEqual(args, (argv,))
        self.assertIs(kwargs["stdin"], guardian_core.subprocess.PIPE)
        self.assertIs(kwargs["stdout"], guardian_core.subprocess.PIPE)
        self.assertIs(kwargs["stderr"], guardian_core.subprocess.PIPE)
        self.assertEqual(kwargs["bufsize"], 0)
        self.assertIs(kwargs["close_fds"], True)
        self.assertNotIn("pass_fds", kwargs)
        self.assertIs(fx.children[0], child)

    def test_pipe_configuration_and_io_enforce_identity_capabilities(self):
        fx, _, os_api = self.make_effects()
        argv = [str(fx.spec["observer"]), "--exact", "d16_observer_server", "--ignored",
                "--nocapture", "--test-threads=1"]
        env = {"PATH": "/usr/bin:/bin", "RUST_TEST_NOCAPTURE": "1"}
        child = fx.spawn(argv, env, fx.spec["base"])
        fx.configure(child)
        self.assertEqual(os_api.set_blocking.call_args_list,
                         [mock.call(10, False), mock.call(11, False), mock.call(12, False)])
        self.assertEqual(fx.read(0, 10), b"x")
        self.assertEqual(fx.write(1, b"y"), 1)
        with self.assertRaises(CustodyError): fx.write(0, b"forbidden")
        with self.assertRaises(CustodyError): fx.read(2, 1)
        with self.assertRaises(CustodyError): fx.read(0, 0)

    def test_dispatcher_stdin_is_not_a_write_capability(self):
        fx, spawned, _ = self.make_effects()
        argv, env = guardian_core.dispatcher(fx.spec)
        child = fx.spawn(argv, env, fx.spec["base"] / "repo")
        self.assertEqual(spawned[0][0], (argv,))
        self.assertEqual(spawned[0][1]["env"], env)
        self.assertEqual(spawned[0][1]["cwd"], fx.spec["base"] / "repo")
        self.assertIs(spawned[0][1]["close_fds"], True)
        with self.assertRaisesRegex(CustodyError, "write capability"):
            fx.write(child.stdin, b"not an input channel")

    def test_dispatcher_rejects_changed_argv_environment_or_working_directory(self):
        fx, spawned, _ = self.make_effects()
        argv, env = guardian_core.dispatcher(fx.spec)
        for changed_argv, changed_env, cwd in (
                (argv + ["extra"], env, fx.spec["base"] / "repo"),
                (argv, {**env, "HOME": "/wrong"}, fx.spec["base"] / "repo"),
                (argv, env, fx.spec["base"])):
            with self.subTest(argv=changed_argv[-1], env_changed=changed_env != env, cwd=cwd):
                with self.assertRaisesRegex(CustodyError, "spawn vocabulary"):
                    fx.spawn(changed_argv, changed_env, cwd)
        self.assertEqual(spawned, [])

    def test_observer_rejects_changed_argv_environment_or_working_directory(self):
        fx, spawned, _ = self.make_effects()
        argv = [str(fx.spec["observer"]), "--exact", "d16_observer_server", "--ignored",
                "--nocapture", "--test-threads=1"]
        env = {"PATH": "/usr/bin:/bin", "RUST_TEST_NOCAPTURE": "1"}
        for changed_argv, changed_env, cwd in (
                (argv + ["extra"], env, fx.spec["base"]),
                (argv, {**env, "HOME": "/wrong"}, fx.spec["base"]),
                (argv, env, fx.spec["base"] / "repo")):
            with self.subTest(argv=changed_argv[-1], env_changed=changed_env != env, cwd=cwd):
                with self.assertRaisesRegex(CustodyError, "spawn vocabulary"):
                    fx.spawn(changed_argv, changed_env, cwd)
        self.assertEqual(spawned, [])

    def test_host_reads_actual_zero_byte_as_eof(self):
        fx = SimpleNamespace(stdin=0, clock=mock.Mock(return_value=1.0),
            wait_readable=mock.Mock(return_value=True), read=mock.Mock(return_value=b""))
        host = Host({"base": Path("/case")}, fx)
        self.assertEqual(host.read_input(5.0), Input("eof"))
        fx.wait_readable.assert_called_once_with(0, 5.0)
        fx.read.assert_called_once_with(0, 1)

    def test_select_is_bounded_by_remaining_shared_clock_deadline(self):
        fx, _, _ = self.make_effects()
        self.assertTrue(fx.wait_readable(0, 4.02))
        with self.assertRaises(CustodyError): fx.wait_readable(3, 4.02)
        fx.select_fn = mock.Mock(return_value=([], [], []))
        self.assertFalse(fx.wait_readable(0, 4.0))
        fx.select_fn.assert_not_called()

    def test_select_tolerates_empty_quanta_until_readiness_or_absolute_deadline(self):
        now = [0.0]
        results = [([], [], []), ([], [], []), ([0], [], [])]
        def select(readers, _writers, _errors, timeout):
            now[0] += min(timeout, 0.01)
            return results.pop(0)
        fx, _, _ = self.make_effects()
        fx.clock = lambda: now[0]
        fx.select_fn = select
        self.assertTrue(fx.wait_readable(0, 0.1))
        self.assertAlmostEqual(now[0], 0.03)

        now[0] = 0.0
        fx.select_fn = lambda _r, _w, _e, timeout: (now.__setitem__(0, now[0] + timeout) or ([], [], []))
        self.assertFalse(fx.wait_readable(0, 0.025))
        self.assertGreaterEqual(now[0], 0.025)

    def test_select_deadline_race_never_passes_negative_timeout(self):
        readings = iter((0.0, 2.0))
        timeouts = []
        fx, _, _ = self.make_effects()
        fx.clock = lambda: next(readings)
        fx.select_fn = lambda _r, _w, _e, timeout: (timeouts.append(timeout) or ([0], [], []))
        self.assertTrue(fx.wait_readable(0, 1.0))
        self.assertEqual(timeouts, [0])

    def test_pause_and_socket_effects_keep_reviewed_bounds_and_clock_ports(self):
        fx, _, _ = self.make_effects()
        fx.pause(0.5)
        with self.assertRaises(CustodyError): fx.pause(1.01)
        fx.sleep.assert_called_once_with(0.5)
        self.assertEqual(fx.clock_ns(), 4_000_000_000)
        connection = mock.Mock()
        fx.configure_socket(connection)
        connection.setblocking.assert_called_once_with(False)
        with self.assertRaises(CustodyError): fx.write(connection, b"control")

    def test_init_and_ready_receipts_are_exclusive_case_files(self):
        recorder = SimpleNamespace(exclusive=mock.Mock())
        fx, _, _ = self.make_effects()
        fx.recorder, fx.deadline = recorder, 8.0
        fx.write_init(b"init\n")
        fx.write_ready(b"ready\n")
        self.assertEqual(recorder.exclusive.call_args_list, [
            mock.call("case", "held-init.raw", b"init\n", 8.0, 16384),
            mock.call("case", "held-ready.json", b"ready\n", 8.0, 16384),
        ])


class PreflightTests(unittest.TestCase):
    def fx(self, kernel):
        return SimpleNamespace(os=kernel, clock_ns=lambda: 1_004_000_000)

    @staticmethod
    def groups():
        return {"gid": 20, "egid": 20, "supplementary": (20, 30)}

    def test_admits_exact_original_pipes_and_configures_only_after_inventory(self):
        kernel = FakeKernel()
        system.preflight(self.fx(kernel), expected_parent={"pid": 77}, prespawn_ns=1_000_000_000,
                         expected_groups=self.groups())
        self.assertEqual(kernel.blocking, [(0, False), (1, False)])

    def test_refuses_extra_inheritance_before_changing_pipe_mode(self):
        kernel = FakeKernel(extra=True)
        kernel.infos[3] = SimpleNamespace(st_dev=2, st_ino=3, st_uid=503,
                                          st_mode=stat.S_IFREG | 0o600)
        with self.assertRaisesRegex(CustodyError, "extra inherited"):
            system.preflight(self.fx(kernel), expected_parent={"pid": 77},
                             prespawn_ns=1_000_000_000, expected_groups=self.groups())
        self.assertEqual(kernel.blocking, [])

    def test_refuses_duplicate_pipe_identity_and_stale_parent_birth(self):
        kernel = FakeKernel()
        kernel.infos[2].st_ino = kernel.infos[1].st_ino
        with self.assertRaisesRegex(CustodyError, "original pipes"):
            system.preflight(self.fx(kernel), expected_parent={"pid": 77},
                             prespawn_ns=1_000_000_000, expected_groups=self.groups())
        self.assertEqual(kernel.blocking, [])
        stale = self.fx(FakeKernel())
        stale.clock_ns = lambda: 6_000_000_000
        with self.assertRaisesRegex(CustodyError, "origin admission"):
            system.preflight(stale, expected_parent={"pid": 77},
                             prespawn_ns=0, expected_groups=self.groups())

    def test_refuses_changed_primary_group_identity(self):
        kernel = FakeKernel()
        kernel.getgid = lambda: 21
        with self.assertRaisesRegex(CustodyError, "child origin admission"):
            system.preflight(self.fx(kernel), expected_parent={"pid": 77},
                             prespawn_ns=1_000_000_000, expected_groups=self.groups())


class ParentAdmissionTests(unittest.TestCase):
    def test_parent_probe_is_temporary_candidate_and_consumed_once(self):
        host = object.__new__(system.BoundHost)
        host.expected_parent = dict(PARENT_IDENTITY)
        host.expected_boot, host.prespawn_ns, host.parent_used = "boot-a", 1_000_000_000, False
        host.registry = SimpleNamespace(candidates=set(), historical={11})
        host.fx = SimpleNamespace(clock_ns=lambda: 1_004_000_000, os=SimpleNamespace(getppid=lambda: 77),
                                  record=mock.Mock(), deadline=None)
        with mock.patch.object(guardian_core.pid_trace_kernel, "read", side_effect=lambda registry, pid, _d:
                               (self.assertIn(pid, registry.candidates),
                                {**PARENT_IDENTITY, "status": 1})[1]) as read, \
             mock.patch.object(guardian_core, "boot", return_value=("boot-a", {"boot": "boot-a"})), \
             mock.patch.object(guardian_core.Host, "admit", return_value=SimpleNamespace(
                 enrollment=SimpleNamespace(boot="boot-a"))) as admit:
            result = host.admit(2.0)
        self.assertEqual(result.enrollment.boot, "boot-a")
        self.assertEqual(host.registry.candidates, set())
        self.assertEqual(host.registry.historical, {11})
        self.assertNotIn(77, host.registry.historical)
        self.assertEqual(host.fx.record.call_args_list[0][0][1], {
            "expected": PARENT_IDENTITY, "observed": {**PARENT_IDENTITY, "status": 1}})
        read.assert_called_once()
        admit.assert_called_once_with(2.0)
        host.enrollment, host.roles = result.enrollment, {}
        host.fx.clock = mock.Mock(return_value=1.1)
        with mock.patch.object(host_module, "census", return_value={"clear": True}) as census:
            host.final_census(result.enrollment, 3.0)
        census.assert_called_once_with(host.registry, {}, "boot-a", 3.0)
        self.assertNotIn(77, host.registry.historical)
        with self.assertRaisesRegex(CustodyError, "consumed"):
            host.admit(3.0)

    def test_parent_identity_mismatch_removes_temporary_candidate(self):
        host = object.__new__(system.BoundHost)
        host.expected_parent = dict(PARENT_IDENTITY)
        host.expected_boot, host.prespawn_ns, host.parent_used = "boot-a", 1_000_000_000, False
        host.registry = SimpleNamespace(candidates=set(), historical=set())
        host.fx = SimpleNamespace(clock_ns=lambda: 1_004_000_000, os=SimpleNamespace(getppid=lambda: 77),
                                  record=mock.Mock(), deadline=None)
        with mock.patch.object(guardian_core.pid_trace_kernel, "read", return_value={**PARENT_IDENTITY, "uid": 502}), \
             mock.patch.object(guardian_core.Host, "admit") as admit:
            with self.assertRaisesRegex(CustodyError, "original parent identity"):
                host.admit(2.0)
        self.assertEqual(host.registry.candidates, set())
        admit.assert_not_called()

    def test_wrong_admitted_boot_refuses_before_ready_notification(self):
        host = object.__new__(system.BoundHost)
        host.expected_boot = "boot-a"
        admission = SimpleNamespace(enrollment=SimpleNamespace(boot="boot-b"))
        with mock.patch.object(guardian_core.Host, "ready") as ready:
            with self.assertRaisesRegex(CustodyError, "ready boot differs"):
                host.ready(admission, 1.0, 2.0)
        ready.assert_not_called()

    def test_boot_mismatch_refuses_before_host_admission_and_removes_candidate(self):
        host = object.__new__(system.BoundHost)
        host.expected_parent = dict(PARENT_IDENTITY)
        host.expected_boot, host.prespawn_ns, host.parent_used = "boot-b", 1_000_000_000, False
        host.registry = SimpleNamespace(candidates=set(), historical=set())
        host.fx = SimpleNamespace(clock_ns=lambda: 1_004_000_000, os=SimpleNamespace(getppid=lambda: 77),
                                  record=mock.Mock(), deadline=None)
        with mock.patch.object(guardian_core.pid_trace_kernel, "read", return_value=host.expected_parent), \
             mock.patch.object(guardian_core, "boot", return_value=("boot-a", {"boot": "boot-a"})), \
             mock.patch.object(guardian_core.Host, "admit") as admit:
            with self.assertRaisesRegex(CustodyError, "parent boot"):
                host.admit(2.0)
        self.assertEqual(host.registry.candidates, set())
        admit.assert_not_called()

    def test_parent_rejects_birth_and_unacceptable_live_status_changes(self):
        for field, value in (("start_seconds", 7), ("start_microseconds", 10),
                             ("status", 9), ("boot", "boot-b")):
            with self.subTest(field=field):
                host = object.__new__(system.BoundHost)
                host.expected_parent = dict(PARENT_IDENTITY)
                host.expected_boot, host.prespawn_ns, host.parent_used = "boot-a", 1_000_000_000, False
                host.registry = SimpleNamespace(candidates=set(), historical=set())
                host.fx = SimpleNamespace(clock_ns=lambda: 1_004_000_000,
                    os=SimpleNamespace(getppid=lambda: 77), record=mock.Mock(), deadline=None)
                with mock.patch.object(guardian_core.pid_trace_kernel, "read",
                                       return_value={**PARENT_IDENTITY, field: value}), \
                     mock.patch.object(guardian_core.Host, "admit") as admit:
                    with self.assertRaises(CustodyError): host.admit(2.0)
                self.assertEqual(host.registry.candidates, set())
                admit.assert_not_called()


class PublicationAndEntryTests(unittest.TestCase):
    @staticmethod
    def entry_fixture(*, case_path="/case", recorder_path="/recorder", spec_base=None,
                      case_identity=(1, 10), recorder_identity=(1, 20), children=()):
        base = Path(spec_base or case_path)
        canonical = {"nonce": "c" * 32, "base": base}
        spec = {**canonical, "fake_interpreter": "/fake/python", "fake_interpreter_sha256": "f",
                "kernel_reader": "/fake/kernel", "kernel_reader_sha256": "k"}
        recorder = SimpleNamespace(admit=mock.Mock(), paths={"case": Path(case_path),
            "recorder": Path(recorder_path)}, pins={"case": (*case_identity, 503, 0o40700),
            "recorder": (*recorder_identity, 503, 0o40700)}, check=mock.Mock())
        effects = SimpleNamespace(recorder=recorder, spec=spec, pin=mock.Mock(), clock=lambda: 10.0,
                                  children=list(children))
        return canonical, effects, recorder

    def test_publish_writes_retained_then_final_and_frames_exact_final_digest(self):
        class Store:
            complete = True
            def __init__(self): self.files = []
            def exclusive(self, key, name, data, deadline, cap):
                self.files.append((key, name, data, deadline, cap))
                return "a" * 64 if name == "held-retained.json" else "b" * 64
            def _within(self, deadline): self.within = deadline
        store = Store()
        output = SimpleNamespace()
        effects = SimpleNamespace(recorder=store, stdout=output,
                                  write=mock.Mock(side_effect=lambda _stream, data: len(data)))
        host = SimpleNamespace(fx=effects, spec={"nonce": "c" * 32},
                               enrollment=SimpleNamespace(boot="boot-a"),
                               retained_evidence=lambda: {"waits": [0, 0]})
        result = SimpleNamespace(reasons=(), qualification_candidate=True, return_allowed=True)
        self.assertTrue(system.publish(host, result, 50.0))
        self.assertEqual([(key, name) for key, name, *_ in store.files],
                         [("recorder", "held-retained.json"), ("recorder", "held-final.json")])
        final = json.loads(store.files[1][2])
        self.assertEqual(final["schema"], "d16-held-final-v1")
        self.assertEqual(final["registered_boot"], "boot-a")
        self.assertEqual(final["retained_evidence_sha256"], "a" * 64)
        effects.write.assert_called_once_with(output,
            f'D16-HELD-FINAL {"c" * 32} {"b" * 64}\n'.encode("ascii"))

    def test_publish_refuses_delayed_final_and_short_frame(self):
        class Store:
            complete = True
            def __init__(self, *, delay=False): self.files, self.now, self.delay = [], 1.0, delay
            def exclusive(self, key, name, data, deadline, cap):
                self.files.append((key, name, data, deadline, cap))
                if self.delay and name == "held-final.json": self.now = deadline
                return "a" * 64
            def _within(self, deadline):
                if self.now >= deadline: raise CustodyError("receipt deadline")
        def inputs(store, write):
            effects = SimpleNamespace(recorder=store, stdout=object(), write=write)
            host = SimpleNamespace(fx=effects, spec={"nonce": "c" * 32},
                enrollment=SimpleNamespace(boot="boot-a"), retained_evidence=lambda: {})
            result = SimpleNamespace(reasons=(), qualification_candidate=True, return_allowed=True)
            return host, result, effects

        delayed = Store(delay=True)
        host, result, effects = inputs(delayed, mock.Mock(return_value=100))
        with self.assertRaisesRegex(CustodyError, "receipt deadline"):
            system.publish(host, result, 5.0)
        effects.write.assert_not_called()

        store = Store()
        host, result, effects = inputs(store, mock.Mock(return_value=1))
        with self.assertRaisesRegex(CustodyError, "short final frame"):
            system.publish(host, result, 5.0)
        effects.write.assert_called_once()

    def test_entry_maps_preflight_refusal_to_65_without_admitting_receipts(self):
        effects = SimpleNamespace(recorder=SimpleNamespace(admit=mock.Mock()), os=object())
        with mock.patch.object(guardian_core, "preflight", side_effect=CustodyError("bad fd")):
            code = system.run_bound("ignored", expected_parent={}, expected_boot="boot-a",
                prespawn_ns=0, expected_groups=(), effects=effects)
        self.assertEqual(code, 65)
        effects.recorder.admit.assert_not_called()

    def test_entry_rejects_case_mismatch_recorder_alias_and_nested_path_before_host(self):
        cases = (("/other-case", "/recorder", "/case", (1, 10), (1, 20)),
                 ("/case", "/case", "/case", (1, 10), (1, 20)),
                 ("/case", "/case/receipts", "/case", (1, 10), (1, 20)),
                 ("/case", "/recorder", "/case", (1, 10), (1, 10)))
        for case_path, recorder_path, spec_base, case_id, recorder_id in cases:
            with self.subTest(case=case_path, recorder=recorder_path, ids=(case_id, recorder_id)):
                _, effects, recorder = self.entry_fixture(case_path=case_path,
                    recorder_path=recorder_path, spec_base=spec_base,
                    case_identity=case_id, recorder_identity=recorder_id)
                host_factory = mock.Mock(side_effect=AssertionError("host must not be constructed"))
                with mock.patch.object(guardian_core, "preflight"):
                    code = system.run_bound("case", expected_parent={}, expected_boot="boot-a",
                        prespawn_ns=10_000_000_000, expected_groups={}, effects=effects,
                        load_spec=lambda _path: {"nonce": "c" * 32, "base": Path("/case")},
                        host_factory=host_factory)
                self.assertEqual(code, 65)
                host_factory.assert_not_called()
                recorder.check.assert_not_called()

    def test_entry_checks_both_pinned_directories_before_host_construction(self):
        canonical, effects, recorder = self.entry_fixture()
        host = SimpleNamespace(registry=SimpleNamespace(originals=[]))
        host_factory = mock.Mock(return_value=host)
        guardian = SimpleNamespace(birth=10.0, run=lambda: SimpleNamespace(
            reasons=(), qualification_candidate=False, return_allowed=True))
        guardian_factory = mock.Mock(return_value=guardian)
        with mock.patch.object(guardian_core, "preflight"), mock.patch.object(guardian_core, "publish", return_value=False):
            code = system.run_bound("case", expected_parent={}, expected_boot="boot-a",
                prespawn_ns=10_000_000_000, expected_groups={}, effects=effects,
                load_spec=lambda _path: canonical, host_factory=host_factory,
                guardian_factory=guardian_factory)
        self.assertEqual(code, 76)
        self.assertEqual([call.args[0] for call in recorder.check.call_args_list], ["case", "recorder"])

    def test_unsettled_result_enters_nonblocking_fake_preserve_hold(self):
        class PreserveObserved(Exception): pass
        hold = SimpleNamespace(wait=mock.Mock(side_effect=[KeyboardInterrupt, PreserveObserved]))
        canonical, effects, _ = self.entry_fixture()
        host = SimpleNamespace(registry=SimpleNamespace(originals=[]))
        guardian = SimpleNamespace(birth=10.0, run=lambda: SimpleNamespace(
            reasons=("unsettled",), qualification_candidate=False, return_allowed=False))
        with mock.patch.object(guardian_core, "preflight"), mock.patch.object(guardian_core, "publish", return_value=False), \
             self.assertRaises(PreserveObserved):
            system.run_bound("case", expected_parent={}, expected_boot="boot-a", prespawn_ns=10_000_000_000,
                expected_groups=(), effects=effects, load_spec=lambda _path: canonical,
                host_factory=lambda *_args: host, guardian_factory=lambda *_args: guardian,
                hold_factory=lambda: hold)
        self.assertEqual(hold.wait.call_count, 2)
        self.assertEqual(effects.pin.call_count, 2)

    def test_unregistered_acquired_child_forces_preserve_instead_of_publishing_pass(self):
        class PreserveObserved(Exception): pass
        child = object()
        canonical, effects, _ = self.entry_fixture(children=(child,))
        host = SimpleNamespace(registry=SimpleNamespace(originals=[]))
        guardian = SimpleNamespace(birth=10.0, run=lambda: SimpleNamespace(
            receipts=(), reasons=(), qualification_candidate=True, return_allowed=True, retain_required=False))
        observed = []
        with mock.patch.object(guardian_core, "preflight"), \
             mock.patch.object(guardian_core, "publish", side_effect=lambda _h, result, deadline:
                               observed.append((result, deadline)) or False), \
             self.assertRaises(PreserveObserved):
            system.run_bound("case", expected_parent={}, expected_boot="boot-a",
                prespawn_ns=10_000_000_000, expected_groups=(), effects=effects,
                load_spec=lambda _path: canonical, host_factory=lambda *_args: host,
                guardian_factory=lambda *_args: guardian,
                hold_factory=lambda: SimpleNamespace(wait=mock.Mock(side_effect=PreserveObserved)))
        self.assertIn("unregistered_original", observed[0][0].reasons)
        self.assertFalse(observed[0][0].return_allowed)

    def test_missing_birth_uses_expired_publication_deadline(self):
        canonical, effects, _ = self.entry_fixture()
        host = SimpleNamespace(registry=SimpleNamespace(originals=[]))
        guardian = SimpleNamespace(birth=None, run=lambda: SimpleNamespace(
            receipts=(), reasons=(), qualification_candidate=True, return_allowed=True, retain_required=False))
        observed = []
        with mock.patch.object(guardian_core, "preflight"), \
             mock.patch.object(guardian_core, "publish", side_effect=lambda _h, _r, deadline:
                               observed.append(deadline) or False):
            code = system.run_bound("case", expected_parent={}, expected_boot="boot-a",
                prespawn_ns=10_000_000_000, expected_groups=(), effects=effects,
                load_spec=lambda _path: canonical, host_factory=lambda *_args: host,
                guardian_factory=lambda *_args: guardian)
        self.assertEqual((code, observed), (76, [0]))


if __name__ == "__main__":
    unittest.main()
