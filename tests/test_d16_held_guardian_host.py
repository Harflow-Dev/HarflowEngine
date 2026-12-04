"""Mock-only checks for the held-guardian host port; never starts a child."""
import unittest
from pathlib import Path
import errno
import hashlib
from types import SimpleNamespace
from unittest import mock

from d16_runtime import held_guardian_host as host_module
from d16_runtime import held_guardian_host_census as census_module
from d16_runtime import held_guardian_host_io as host_io
from d16_runtime.held_guardian_receipts import Admission, Enrollment
from d16_runtime.held_guardian_host_io import ObserverChild
from d16_runtime.policy import CustodyError


class Stream:
    def __init__(self, name):
        self.name = name
        self.closed = False
        self.close_calls = 0

    def close(self):
        self.close_calls += 1
        self.closed = True


class Child:
    def __init__(self, pid=731):
        self.pid = pid
        self.stdin, self.stdout, self.stderr = (Stream("stdin"), Stream("stdout"),
                                                Stream("stderr"))
        self.wait_calls = []
        self.wait_result = 0

    def wait(self, *, timeout):
        self.wait_calls.append(timeout)
        return self.wait_result


class Effects:
    def __init__(self, child=None):
        self.now = 10.0
        self.child = child or Child()
        self.spawn_calls = []
        self.configured = []
        self.reads = {"stdout": [b"row\n", b""],
                      "stderr": [b"", b""]}
        self.writes = []
        self.configure_error = None
        self.records = []

    def record(self, event, payload, deadline):
        self.records.append((event, payload, deadline))

    def clock(self):
        return self.now

    def clock_ns(self):
        return int(self.now * 1_000_000_000)

    def pause(self, seconds):
        self.now += seconds

    def spawn(self, argv, env, cwd):
        self.spawn_calls.append((argv, env, cwd))
        return self.child

    def configure(self, child):
        self.configured.append(child)
        if self.configure_error:
            raise self.configure_error

    def read(self, stream, cap):
        value = self.reads[stream.name].pop(0)
        return value

    def write(self, stream, data):
        self.writes.append((stream, data))
        return len(data)


def spec():
    return {"base": Path("/private/case"), "nonce": "n" * 32,
            "kernel_reader": "/private/kernel-reader"}


def admitted_spec():
    result = spec()
    result.update(mode="output-control", ctl=Path("/private/ctl"),
                  observer=Path("/private/observer"), fake=Path("/private/fake"),
                  fake_interpreter=Path("/usr/bin/python3"))
    for key in ("ctl", "observer", "fake", "fake_interpreter", "kernel_reader"):
        result[key + "_sha256"] = key + "-digest"
    return result


class Socket:
    def __init__(self):
        self.close_calls = 0

    def close(self):
        self.close_calls += 1


class PortEffects(Effects):
    def __init__(self):
        super().__init__()
        self.stdin = Stream("guardian-stdin")
        self.stdout = Stream("guardian-stdout")
        self.write_results = []
        self.read_result = b""
        self.readable = True
        self.initial_files = []
        self.ready_files = []
        self.pins = []
        self.checkpoint_value = None

    def pin(self, path, digest):
        self.pins.append((path, digest))

    def corroborate(self, *args):
        self.corroborate_args = args
        return {"binding": "fixture"}

    def checkpoint(self, *args):
        return self.checkpoint_value

    def write_init(self, data):
        self.initial_files.append(data)

    def write_ready(self, data):
        self.ready_files.append(data)

    def wait_readable(self, stream, deadline):
        self.asserted_wait = (stream, deadline)
        return self.readable

    def read(self, stream, cap):
        self.last_read = (stream, cap)
        return self.read_result

    def write(self, stream, data):
        self.write_results.append((stream, data))
        return len(data)


class HeldGuardianPortTests(unittest.TestCase):
    def admitted_host(self, *, corrupt_offset=False):
        frame = b'{"subtype":"init","type":"system"}\n'
        enrollment = Enrollment("boot-a", "fake-token", "writer-token", "owner-token")
        roles = {
            role: {"identity": SimpleNamespace(pid=pid, start_seconds=1,
                                                start_microseconds=2, boot_uuid="boot-a"),
                   "ppid": 1, "pgid": pid, "session": pid,
                   "path": "/private/ctl" if role != "fake" else "/usr/bin/python3"}
            for role, pid in (("owner", 11), ("writer", 12), ("fake", 13))
        }
        fx = PortEffects()
        fx.checkpoint_value = {
            "database_identity": "db", "ownership_phase": "owned",
            "ownership_revision": 1, "lifecycle_revision": 1,
            "stdout_offset": len(frame) + int(corrupt_offset), "stderr_offset": 0,
            "stdout": {"data": frame, "device": 1, "inode": 2, "length": len(frame),
                       "sha256": hashlib.sha256(frame).hexdigest()},
            "stderr": {"data": b"", "device": 1, "inode": 3, "length": 0,
                       "sha256": hashlib.sha256(b"").hexdigest()},
        }
        host = host_module.Host(admitted_spec(), fx,
                                enroll=lambda *_args: roles)
        host.observer = SimpleNamespace(pending_helpers=[])
        host._start = mock.Mock(return_value=object())

        def accept(_launch, _deadline):
            host.task = "task-1"
            host.init_length = len(frame)

        host._accept = mock.Mock(side_effect=accept)

        def record_roles(_deadline):
            host.enrollment = enrollment
            host.records = {role: {"pid": sample["identity"].pid, "boot": "boot-a"}
                            for role, sample in roles.items()}
            host.sealed_hash = "sealed-hash"

        host._record_roles = mock.Mock(side_effect=record_roles)
        return host, fx, roles, enrollment

    def test_admit_and_pre_close_complete_with_injected_role_and_census_facts(self):
        host, fx, roles, enrollment = self.admitted_host()
        with mock.patch.object(host_module, "live_census", return_value={}) as live_census:
            admission = host.admit(20.0)
        self.assertEqual(admission, Admission(enrollment))
        self.assertEqual(fx.initial_files, [fx.checkpoint_value["stdout"]["data"]])
        self.assertEqual(len(fx.ready_files), 1)
        self.assertEqual(fx.pins, [])  # The exact sealed caller admitted the supplied spec.
        live_census.assert_called_once_with(host.registry, roles, 20.0)

        sample_calls = []
        def sample(pid):
            sample_calls.append(pid)
            return next(value for value in roles.values()
                        if value["identity"].pid == pid)
        host.sample = sample
        host._record_roles = mock.Mock()
        with mock.patch.object(host_module, "boot", return_value=("boot-a", {"boot": "boot-a"})), \
             mock.patch.object(host_module, "live_census", return_value={"clear": True}) as live_census:
            receipt = host.pre_close(enrollment, 30.0)

        self.assertEqual(receipt.observed_at, fx.now)
        self.assertEqual(set(sample_calls), {11, 12, 13})
        live_census.assert_called_once_with(host.registry, roles, 30.0)

    def test_admit_rejects_changed_initial_output_offset_without_ready_receipt(self):
        host, fx, _, _ = self.admitted_host(corrupt_offset=True)
        with mock.patch.object(host_module, "live_census", return_value={}):
            with self.assertRaisesRegex(CustodyError, "initial output differs"):
                host.admit(20.0)
        self.assertEqual(fx.initial_files, [])
        self.assertEqual(fx.ready_files, [])

    def test_pre_close_rejects_changed_original_role_evidence(self):
        host, _, _, enrollment = self.admitted_host()
        with mock.patch.object(host_module, "live_census", return_value={}):
            host.admit(20.0)
        changed = Enrollment("boot-b", "other-fake", "other-writer", "other-owner")
        host._record_roles = mock.Mock(side_effect=lambda _deadline:
                                       setattr(host, "enrollment", changed))
        host.sample = lambda pid: next(value for value in host.roles.values()
                                       if value["identity"].pid == pid)
        with mock.patch.object(host_module, "boot", return_value=("boot-a", {})), \
             mock.patch.object(host_module, "live_census", return_value={}):
            with self.assertRaisesRegex(CustodyError, "registration changed"):
                host.pre_close(enrollment, 30.0)

    def test_failed_admission_still_settles_owned_split_outputs_and_wait(self):
        fx = Effects()
        host = host_module.Host({**spec(), "mode": "output-control"}, fx)

        def acquire_then_fail(deadline):
            host.registry.acquire(host_io.INVENTORY, host_io.ENV, deadline)
            raise CustodyError("injected admission failure")

        host._start = acquire_then_fail
        with self.assertRaisesRegex(CustodyError, "injected admission failure"):
            host.admit(20.0)
        self.assertEqual(len(host.registry.originals), 1)
        original = host.registry.originals[0]
        self.assertFalse(original.complete)

        result = host.settle_owned(30.0)

        self.assertTrue(result.complete)
        self.assertTrue(result.clean)
        self.assertTrue(original.stdout_eof and original.stderr_eof)
        self.assertEqual(original.wait_result, 0)
        self.assertEqual(original.child.wait_calls, [0])
        self.assertTrue(any(event == "owned-result" for event, _, _ in fx.records))

    def test_settle_owned_none_inspects_facts_without_host_io_or_wait(self):
        fx = mock.Mock()
        fx.clock.return_value = 10.0
        host = host_module.Host(spec(), fx)
        original = mock.Mock(kind="metadata", complete=False, failed=False,
                             stdin_closed=False)
        host.registry.originals.append(original)

        result = host.settle_owned(None)

        self.assertFalse(result.complete)
        original.wait.assert_not_called()
        original.child.stdin.close.assert_not_called()
        fx.record.assert_not_called()
        fx.spawn.assert_not_called()
        fx.read.assert_not_called()
        fx.clock.assert_called_once_with()  # Result stamp only; no custody action was attempted.

    def test_read_input_distinguishes_eof_data_and_timeout_without_forwarding(self):
        fx = PortEffects()
        host = host_module.Host(spec(), fx)

        self.assertEqual(host.read_input(20.0).kind, "eof")
        fx.read_result = b"x"
        self.assertEqual(host.read_input(20.0).kind, "data")
        fx.readable = False
        self.assertEqual(host.read_input(20.0).kind, "timeout")

        self.assertEqual(fx.last_read, (fx.stdin, 1))
        self.assertEqual(fx.write_results, [])

    def test_cooperative_close_closes_listener_and_accepted_socket_once(self):
        fx = PortEffects()
        host = host_module.Host(spec(), fx)
        host.listener, host.control = Socket(), Socket()
        listener, control = host.listener, host.control

        self.assertEqual(host.close_fake().status, "closed")

        self.assertEqual(listener.close_calls, 1)
        self.assertEqual(control.close_calls, 1)
        self.assertIsNone(host.listener)
        self.assertIsNone(host.control)
        with self.assertRaisesRegex(CustodyError, "already attempted"):
            host.close_fake()
        self.assertEqual(listener.close_calls, 1)
        self.assertEqual(control.close_calls, 1)

    def test_partial_admission_closes_listener_and_preserves_unknown_disposition(self):
        fx = PortEffects()
        host = host_module.Host(spec(), fx)
        host.listener = Socket()
        host.release_possible = True
        listener = host.listener

        self.assertEqual(host.close_fake().status, "unresolved")

        self.assertEqual(listener.close_calls, 1)
        self.assertIsNone(host.listener)
        self.assertIsNone(host.control)

    def test_ready_writes_compact_notification_only_to_supplied_stdout(self):
        fx = PortEffects()
        host = host_module.Host(spec(), fx)
        host.admission = Admission(Enrollment("boot", "fake", "writer", "owner"))
        host.receipt = b"private receipt"
        admission = host.admission

        host.ready(admission, 10.25, 20.0)

        stream, frame = fx.write_results[-1]
        self.assertIs(stream, fx.stdout)
        self.assertTrue(frame.startswith(b"D16-HELD-READY " + spec()["nonce"].encode() + b" 10250000000 "))
        self.assertEqual(frame.count(b"\n"), 1)
        with self.assertRaisesRegex(CustodyError, "ready one-shot"):
            host.ready(admission, 10.25, 20.0)

    def test_observation_is_bound_to_exact_role_and_registered_boot(self):
        fx = PortEffects()
        host = host_module.Host(spec(), fx)
        enrollment = Enrollment("boot-a", "fake-token", "writer-token", "owner-token")
        host.enrollment = enrollment
        host.spec["observer_sha256"] = "a" * 64
        host.sealed_hash = "b" * 64
        host.observer_limit = 20.0
        host.records["writer"] = {"pid": 11, "start_seconds": 1, "start_microseconds": 2,
                                   "boot": "boot-a", "ppid": 1, "pgid": 11,
                                   "session": 11, "executable": "/private/ctl", "uid": 503}
        host.observer = mock.Mock(exchanges=[{"request": b"observe writer\n",
                                              "reply": b"D16/1 observation Dead\n"}])
        boots = [("boot-a", {"boot": "boot-a"}), ("boot-a", {"boot": "boot-a"})]
        decoded = {"status": "observed_absent", "start_ns": 10_000_000_000,
                   "end_ns": 11_000_000_000}
        with mock.patch.object(host_module, "boot", side_effect=boots), \
             mock.patch.object(host, "_request", return_value="dead"), \
             mock.patch.object(host_module, "observation_evidence", return_value=decoded) as evidence:
            row = host.observe("writer", enrollment, 20.0)

        self.assertEqual(row.role, "writer")
        self.assertEqual(row.boot, "boot-a")
        self.assertEqual(row.identity, "writer-token")
        pin = evidence.call_args.args[1]
        self.assertEqual(pin["role"], "writer")
        self.assertEqual(pin["identity"]["pid"], 11)

    def test_observation_refuses_boot_change_without_a_dead_receipt(self):
        fx = PortEffects()
        host = host_module.Host(spec(), fx)
        enrollment = Enrollment("boot-a", "fake-token", "writer-token", "owner-token")
        host.enrollment = enrollment
        host.spec["observer_sha256"] = "a" * 64
        host.sealed_hash = "b" * 64
        host.observer_limit = 20.0
        host.records["writer"] = {"pid": 11, "start_seconds": 1, "start_microseconds": 2,
                                   "boot": "boot-a", "ppid": 1, "pgid": 11,
                                   "session": 11, "executable": "/private/ctl", "uid": 503}
        host.observer = mock.Mock(exchanges=[{"request": b"observe writer\n",
                                              "reply": b"D16/1 observation Dead\n"}])
        boots = [("boot-a", {}), ("boot-b", {})]
        decoded = {"status": "observed_absent", "start_ns": 10_000_000_000,
                   "end_ns": 11_000_000_000}
        with mock.patch.object(host_module, "boot", side_effect=boots), \
             mock.patch.object(host, "_request", return_value="dead"), \
             mock.patch.object(host_module, "observation_evidence", return_value=decoded):
            with self.assertRaisesRegex(CustodyError, "boot mismatch"):
                host.observe("writer", enrollment, 20.0)

    def test_observer_original_wait_is_capped_by_current_phase_deadline(self):
        original = mock.Mock(pid=55, stdin=Stream("in"), stdout=Stream("out"),
                             stderr=Stream("err"))
        original.wait.return_value = 0
        now = [12.0]
        proxy = ObserverChild(original, lambda: now[0], lambda: 13.0)

        self.assertEqual(proxy.wait(timeout=10.0), 0)
        original.wait.assert_called_once_with(timeout=1.0)
        self.assertIs(proxy.stdout, original.stdout)

    def observation_host(self, *, boot_id="12345678-1234-4234-8234-123456789abc"):
        fx = PortEffects()
        host = host_module.Host(spec(), fx)
        host.spec["observer_sha256"] = "a" * 64
        host.sealed_hash = "b" * 64
        role_record = dict(pid=11, start_seconds=7, start_microseconds=8, boot=boot_id,
                           ppid=1, pgid=11, session=11, executable="/private/ctl")
        host.records["writer"] = role_record
        enrollment = Enrollment(boot_id, "fake-token", "writer-token", "owner-token")
        host.enrollment = enrollment
        host.observer = SimpleNamespace(exchanges=[])
        return host, fx, enrollment

    @staticmethod
    def boot_probe(boot_id, start_ns):
        return dict(start_ns=start_ns, end_ns=start_ns + 1,
                    argv=["/usr/sbin/sysctl", "-n", "kern.bootsessionuuid"],
                    stdout=(boot_id + "\n").encode(), stderr=b"", exit_status=0,
                    stdout_eof=True, stderr_eof=True)

    def test_boot_mismatch_retains_raw_bracket_before_real_decoder_refusal(self):
        expected = "12345678-1234-4234-8234-123456789abc"
        changed = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa"
        host, fx, enrollment = self.observation_host(boot_id=expected)
        host.observer.exchanges = [{"request": b"observe writer\n",
                                    "reply": b"D16/1 observation Dead\n"}]
        host._request = mock.Mock(return_value="dead")
        fx.clock_ns = mock.Mock(side_effect=[20_000_000_000, 21_000_000_000])
        boots = [(expected, self.boot_probe(expected, 10_000_000_000)),
                 (changed, self.boot_probe(changed, 30_000_000_000))]
        with mock.patch.object(host_module, "boot", side_effect=boots):
            with self.assertRaisesRegex(ValueError, "boot"):
                host.observe("writer", enrollment, 20.0)

        self.assertEqual(len(host.observations), 1)
        raw = host.observations[0]
        self.assertIsNone(raw["decoded"])
        self.assertEqual(raw["bracket"]["after"]["stdout"], (changed + "\n").encode())
        self.assertTrue(host.observer_fault)
        self.assertTrue(host.rejected_observations)

    def test_matching_then_dead_records_ordered_transient_then_absence(self):
        boot_id = "12345678-1234-4234-8234-123456789abc"
        host, fx, enrollment = self.observation_host(boot_id=boot_id)
        statuses = iter(("matching", "dead"))

        def request(_method, _role):
            status = next(statuses)
            reply = (b"D16/1 observation Matching\n" if status == "matching"
                     else b"D16/1 observation Dead\n")
            host.observer.exchanges.append({"request": b"observe writer\n", "reply": reply})
            return status

        host._request = mock.Mock(side_effect=request)
        fx.clock_ns = mock.Mock(side_effect=[20_000_000_000, 21_000_000_000,
                                              50_000_000_000, 51_000_000_000])
        probes = [(boot_id, self.boot_probe(boot_id, start))
                  for start in (10_000_000_000, 30_000_000_000,
                                40_000_000_000, 60_000_000_000)]
        with mock.patch.object(host_module, "boot", side_effect=probes):
            result = host.observe("writer", enrollment, 20.0)

        self.assertEqual(result.outcome, "dead")
        self.assertEqual([entry["decoded"]["status"] for entry in host.observations],
                         ["reported_matching", "observed_absent"])
        self.assertLess(host.observations[0]["bracket"]["exchange"]["start_ns"],
                        host.observations[1]["bracket"]["exchange"]["start_ns"])
        self.assertFalse(host.observer_fault)

    def test_observer_raw_snapshot_survives_recorder_failure_and_is_immutable(self):
        fx = PortEffects()
        host = host_module.Host(spec(), fx)
        host.phase_deadline = 20.0
        host.observer = SimpleNamespace(
            sample=lambda _pid: "sampled", raw_stdout=bytearray(b"original stdout"),
            raw_stderr=bytearray(b"original stderr"), exchanges=[{"request": b"raw"}],
            stdout_eof=False, stderr_eof=False, wait_result=None, stdin_closed=False,
            close_attempted=False, early_exit_result=None,
            errors=[], canonical_frames=[b"frame"], pending_helpers=set(),
            capture_complete=False)
        fx.record = mock.Mock(side_effect=OSError("journal unavailable"))

        with self.assertRaisesRegex(OSError, "journal unavailable"):
            host._request("sample", 11)

        snapshot = host.retained_evidence()
        self.assertTrue(host.observer_fault)
        self.assertEqual(snapshot["observer"]["stdout"], b"original stdout")
        self.assertEqual(snapshot["observer"]["stderr"], b"original stderr")
        with self.assertRaises(TypeError):
            snapshot["observer"]["stdout"] = b"replaced"

    def test_zero_acquisition_custody_refuses_after_release_may_have_started(self):
        host = host_module.Host(spec(), PortEffects())
        host.release_possible = True
        with mock.patch.object(host_module, "unacquired_census") as census:
            with self.assertRaisesRegex(CustodyError, "no-acquisition proof unavailable"):
                host.final_census(None, 20.0)
        census.assert_not_called()


class HeldGuardianCensusTests(unittest.TestCase):
    def test_numeric_census_accepts_only_one_exact_kernel_sentinel(self):
        data = b"0 0 0 0\n1 0 1 0\n9 1 9 503\n"
        self.assertEqual(census_module.numeric(data), {1: (0, 1, 0), 9: (1, 9, 503)})
        with self.assertRaisesRegex(CustodyError, "duplicate kernel sentinel"):
            census_module.numeric(b"0 0 0 0\n0 0 0 0\n1 0 1 0\n")

    def test_numeric_census_rejects_noncanonical_or_missing_pid_one(self):
        for data in (b"01 0 1 0\n", b"2 0 2 503\n", b"1 2 1 0\n"):
            with self.subTest(data=data), self.assertRaises(CustodyError):
                census_module.numeric(data)

    def test_associated_census_tracks_transitive_descendants(self):
        rows = {1: (0, 1, 0), 10: (1, 10, 503), 11: (10, 10, 503),
                12: (11, 10, 503), 20: (1, 20, 501)}
        self.assertEqual(census_module.associated(rows, {10}), {10, 11, 12})

    def test_final_census_rejects_scoped_or_reused_pid_residual(self):
        owner = {"identity": mock.Mock(pid=10), "pgid": 10, "session": 10}
        writer = {"identity": mock.Mock(pid=11), "pgid": 10, "session": 10}
        fake = {"identity": mock.Mock(pid=12), "pgid": 10, "session": 10}
        roles = {"owner": owner, "writer": writer, "fake": fake}

        class Owned:
            def __init__(self, result):
                self.result = result
                self.started_ns = 1
                self.ended_ns = 2
                self.stdout_eof = self.stderr_eof = True

            def wait(self):
                return self.result

        class Clock:
            def clock(self):
                return 10.0

            def clock_ns(self):
                return 10_000_000_000

            def record(self, event, payload, deadline):
                return None

        class Registry:
            def __init__(self):
                self.spec = spec()
                self.fx = Clock()
                self.historical = set()
                self.session_evidence = []
                self.outputs = [b"12345678-1234-4234-8234-123456789abc\n"] * 2
                self.rows = b"1 0 1 0\n10 1 10 503\n"

            def command(self, argv, env, *, deadline):
                return Owned((0, self.outputs.pop(0), b""))

            def acquire(self, argv, env, deadline):
                if argv[0] == "/bin/ps":
                    return Owned((0, self.rows, b""))
                return Owned((1, b"", b""))

        with self.assertRaisesRegex(CustodyError, "scoped or historical PID remains"):
            census_module.census(Registry(), roles,
                                 "12345678-1234-4234-8234-123456789abc", 20.0)

    def test_final_census_keeps_unknown_session_disposition_unresolved(self):
        owner = {"identity": mock.Mock(pid=10), "pgid": 10, "session": 10}
        writer = {"identity": mock.Mock(pid=11), "pgid": 10, "session": 10}
        fake = {"identity": mock.Mock(pid=12), "pgid": 10, "session": 10}
        roles = {"owner": owner, "writer": writer, "fake": fake}

        class Owned:
            def __init__(self, result):
                self.result = result
                self.started_ns = 1
                self.ended_ns = 2
                self.stdout_eof = self.stderr_eof = True

            def wait(self):
                return self.result

        class Clock:
            def clock(self):
                return 10.0

            def clock_ns(self):
                return 10_000_000_000

            def getsid(self, pid):
                raise OSError(errno.EPERM, "denied")

            def record(self, event, payload, deadline):
                return None

        class Registry:
            def __init__(self):
                self.spec = spec()
                self.fx = Clock()
                self.historical = set()
                self.session_evidence = []
                self.outputs = [b"12345678-1234-4234-8234-123456789abc\n"] * 2
                self.rows = b"1 0 1 0\n"

            def command(self, argv, env, *, deadline):
                return Owned((0, self.outputs.pop(0), b""))

            def acquire(self, argv, env, deadline):
                if argv[0] == "/bin/ps":
                    return Owned((0, self.rows, b""))
                return Owned((1, b"", b""))

        with self.assertRaisesRegex(CustodyError, "session sweep unavailable"):
            census_module.census(Registry(), roles,
                                 "12345678-1234-4234-8234-123456789abc", 20.0)

    def test_final_census_accepts_clear_numeric_and_session_evidence(self):
        owner = {"identity": mock.Mock(pid=10), "pgid": 10, "session": 10}
        writer = {"identity": mock.Mock(pid=11), "pgid": 10, "session": 10}
        fake = {"identity": mock.Mock(pid=12), "pgid": 10, "session": 10}
        roles = {"owner": owner, "writer": writer, "fake": fake}

        class Owned:
            def __init__(self, result):
                self.result = result
                self.started_ns = 1
                self.ended_ns = 2
                self.stdout_eof = self.stderr_eof = True

            def wait(self):
                return self.result

        class Clock:
            def clock(self):
                return 10.0

            def clock_ns(self):
                return 10_000_000_000

            def getsid(self, pid):
                return 1

            def record(self, event, payload, deadline):
                return None

        class Registry:
            def __init__(self):
                self.spec = spec()
                self.fx = Clock()
                self.historical = set()
                self.session_evidence = []
                self.outputs = [b"12345678-1234-4234-8234-123456789abc\n"] * 2
                self.rows = b"1 0 1 0\n"

            def command(self, argv, env, *, deadline):
                return Owned((0, self.outputs.pop(0), b""))

            def acquire(self, argv, env, deadline):
                if argv[0] == "/bin/ps":
                    return Owned((0, self.rows, b""))
                return Owned((1, b"", b""))

        evidence = census_module.census(Registry(), roles,
                                        "12345678-1234-4234-8234-123456789abc", 20.0)
        self.assertEqual(evidence["rows"], {1: (0, 1, 0)})
        self.assertEqual(evidence["sessions"], {1: 1})
        self.assertEqual(evidence["vanished"], [])

    def unacquired_registry(self, values):
        class Effects:
            def __init__(self):
                self.now = 10.0
                self.values = iter(values)
                self.absence_calls = []
                self.records = []

            def clock(self):
                return self.now

            def state_absent(self, base, deadline):
                self.absence_calls.append((base, deadline))
                return next(self.values)

            def record(self, event, payload, deadline):
                self.records.append((event, payload, deadline))

        class Registry:
            def __init__(self):
                self.spec = spec()
                self.fx = Effects()

        return Registry()

    def test_unacquired_absent_state_is_bracketed_without_lsof(self):
        registry = self.unacquired_registry([True, True, True])
        boot_value = "12345678-1234-4234-8234-123456789abc"
        with mock.patch.object(census_module, "boot", side_effect=[(boot_value, {"n": 1}),
                                                                      (boot_value, {"n": 2})]) as boot, \
             mock.patch.object(census_module, "holders") as holders:
            current, evidence = census_module.unacquired_census(registry, 20.0)

        self.assertEqual(current, boot_value)
        self.assertEqual(evidence["absence"], [True, True, True])
        self.assertEqual(boot.call_count, 2)
        holders.assert_not_called()
        self.assertEqual(registry.fx.records[0][0], "unacquired-state-census")

    def test_unacquired_present_state_requires_holder_check(self):
        registry = self.unacquired_registry([False, False, False])
        boot_value = "12345678-1234-4234-8234-123456789abc"
        with mock.patch.object(census_module, "boot", return_value=(boot_value, {})), \
             mock.patch.object(census_module, "holders") as holders:
            census_module.unacquired_census(registry, 20.0)
        holders.assert_called_once_with(registry, 20.0)

    def test_unacquired_state_change_or_unknown_identity_fails_closed(self):
        for values in ([True, False], [None]):
            registry = self.unacquired_registry(values)
            boot_value = "12345678-1234-4234-8234-123456789abc"
            with self.subTest(values=values), \
                 mock.patch.object(census_module, "boot", return_value=(boot_value, {})), \
                 mock.patch.object(census_module, "holders") as holders, \
                 self.assertRaisesRegex(CustodyError, "state absence"):
                census_module.unacquired_census(registry, 20.0)
            holders.assert_not_called()
            self.assertEqual(registry.fx.records[0][0], "unacquired-state-census")


class HeldGuardianRegistryTests(unittest.TestCase):
    def test_spawned_original_is_registered_before_post_spawn_configuration(self):
        fx = Effects()
        registry = host_io.Registry(spec(), fx)

        def fail_after_observing_registration(child):
            self.assertIs(child, fx.child)
            self.assertEqual(len(registry.originals), 1)
            self.assertIs(registry.originals[0].child, child)
            raise OSError("nonblocking setup failed")

        fx.configure = fail_after_observing_registration
        with self.assertRaisesRegex(OSError, "nonblocking setup failed"):
            registry.acquire(host_io.INVENTORY, host_io.ENV, 20.0)
        self.assertEqual(len(registry.originals), 1)
        self.assertEqual(registry.originals[0].argv, tuple(host_io.INVENTORY))
        self.assertEqual(fx.records[0][0], "owned-acquired")
        self.assertEqual(fx.records[0][1]["pid"], fx.child.pid)

    def test_owned_command_requires_both_read_zero_eofs_and_original_wait(self):
        fx = Effects()
        registry = host_io.Registry(spec(), fx)
        owned = registry.acquire(host_io.INVENTORY, host_io.ENV, 20.0)

        self.assertFalse(owned.step())
        self.assertFalse(owned.stdout_eof)
        self.assertTrue(owned.stderr_eof)
        self.assertEqual(fx.child.wait_calls, [])
        result = owned.wait()

        self.assertEqual(result, (0, b"row\n", b""))
        self.assertTrue(owned.stdout_eof)
        self.assertTrue(owned.stderr_eof)
        self.assertTrue(owned.complete)
        self.assertEqual(fx.child.wait_calls, [0])
        self.assertTrue(fx.child.stdin.closed)
        self.assertEqual(fx.child.stdout.close_calls, 1)
        self.assertEqual(fx.child.stderr.close_calls, 1)

    def test_output_cap_failure_retains_original_as_unsettled(self):
        fx = Effects()
        stdout_reads = iter((b"x" * 262145, b""))
        fx.read = lambda stream, cap: (next(stdout_reads) if stream.name == "stdout"
                                       else b"")
        registry = host_io.Registry(spec(), fx)
        owned = registry.acquire(host_io.INVENTORY, host_io.ENV, 20.0)

        with self.assertRaisesRegex(CustodyError, "owned command incomplete or late"):
            owned.wait()

        self.assertIn(owned, registry.originals)
        self.assertTrue(owned.failed)
        self.assertTrue(owned.complete)  # EOFs and wait settle; over-cap remains adverse.

    def test_unsettled_original_blocks_starting_another_metadata_child(self):
        fx = Effects()
        registry = host_io.Registry(spec(), fx)
        first = registry.acquire(host_io.INVENTORY, host_io.ENV, 20.0)
        # No read has reached both EOFs and no wait belongs to this original.
        with self.assertRaisesRegex(CustodyError, "prior metadata custody unresolved"):
            registry.acquire(host_io.NUMERIC, host_io.ENV, 20.0)
        self.assertEqual(len(fx.spawn_calls), 1)
        self.assertFalse(first.complete)

    def test_metadata_stdin_is_distinct_from_empty_stdin(self):
        fx = Effects()
        registry = host_io.Registry(spec(), fx)
        registry.acquire(host_io.INVENTORY, host_io.ENV, 20.0)
        self.assertEqual(fx.writes, [])
        self.assertTrue(fx.child.stdin.closed)

    def test_metadata_rejects_an_unadmitted_command_before_spawn(self):
        fx = Effects()
        registry = host_io.Registry(spec(), fx)
        with self.assertRaisesRegex(CustodyError, "metadata command vocabulary"):
            registry.acquire(["/bin/echo", "unexpected"], host_io.ENV, 20.0)
        self.assertEqual(fx.spawn_calls, [])

    def test_timeout_keeps_original_and_prevents_a_new_metadata_acquisition(self):
        fx = Effects()
        fx.reads = {"stdout": [BlockingIOError(), BlockingIOError()],
                    "stderr": [BlockingIOError(), BlockingIOError()]}
        # Turn the configured reads into a repeatable nonblocking timeout.
        def no_data(stream, cap):
            raise BlockingIOError()
        fx.read = no_data
        registry = host_io.Registry(spec(), fx)
        first = registry.acquire(host_io.INVENTORY, host_io.ENV, 10.02)
        with self.assertRaisesRegex(CustodyError, "owned command incomplete or late"):
            first.wait()
        self.assertIn(first, registry.originals)
        self.assertFalse(first.complete)
        self.assertEqual(fx.child.stdout.close_calls, 0)
        self.assertEqual(fx.child.stderr.close_calls, 0)
        with self.assertRaisesRegex(CustodyError, "prior metadata custody unresolved"):
            registry.acquire(host_io.NUMERIC, host_io.ENV, 20.0)
        self.assertEqual(len(fx.spawn_calls), 1)

    def test_inventory_phase_allocation_is_bounded_before_spawn(self):
        fx = Effects()
        registry = host_io.Registry(spec(), fx)
        registry.counts["admit"] = host_io.BUDGETS["admit"]
        with self.assertRaisesRegex(CustodyError, "metadata phase allocation"):
            registry.acquire(host_io.INVENTORY, host_io.ENV, 20.0)
        self.assertEqual(fx.spawn_calls, [])


if __name__ == "__main__":
    unittest.main()
