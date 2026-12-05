"""Mock-only tests for the held-writer sampler system port."""

import json
import hashlib
import os
import subprocess
import unittest
from types import SimpleNamespace
from unittest import mock

from d16_runtime.held_writer_sampler_system import SamplerSystem
from d16_runtime import held_writer_sampler_system as sampler_system_module
from d16_runtime.pid_trace_host import Refusal
from d16_runtime.pid_trace_kernel import argv as kernel_argv
from d16_runtime.pid_trace_observer import PS
from d16_runtime.policy import CustodyError


BOOT = "12345678-1234-4234-8234-123456789abc"
BASE = "/private/synthetic-case"
BINDING = {"generation": "a" * 32, "task": "task_1", "attempt": "b" * 32}


def pins():
    return {"roles": {
        "owner": dict(pid=701, ppid=1, uid=503, pgid=701, session=701,
            boot=BOOT, start_seconds=1001, start_microseconds=1,
            executable="/opt/harflow/ctl"),
        "writer": dict(pid=702, ppid=701, uid=503, pgid=701, session=701,
            boot=BOOT, start_seconds=1002, start_microseconds=2,
            executable="/opt/harflow/ctl"),
        "fake": dict(pid=703, ppid=701, uid=503, pgid=701, session=701,
            boot=BOOT, start_seconds=1003, start_microseconds=3,
            executable="/opt/harflow/fake")},
        "binding": dict(BINDING), "base": BASE, "state_root": BASE + "/state"}


class Stream:
    def __init__(self, fd, child=None): self.fd, self.child, self.closed = fd, child, False
    def fileno(self): return self.fd
    def close(self): self.closed = True


class FakeChild:
    def __init__(self, pid, argv, control):
        self.pid, self.argv = pid, tuple(argv)
        self.stdin = Stream(pid * 10) if control else None
        self.stdout, self.stderr = Stream(pid * 10 + 1), Stream(pid * 10 + 2)
        self.stdout.child = self.stderr.child = self
        if self.stdin is not None: self.stdin.child = self
        self.input_data = None
        self.status = None
        self.returncode = None
        self.stdout_chunks = None
        self.stderr_chunks = [b""]

    def poll(self): return self.status


class FakeSelector:
    def __init__(self, fixture): self.registered, self.fixture, self.select_count = {}, fixture, 0
    def register(self, stream, _events, data):
        self.registered[stream] = SimpleNamespace(fileobj=stream, data=data)
    def unregister(self, stream): self.registered.pop(stream, None)
    def select(self, _timeout):
        self.select_count += 1
        ready = [key for key in tuple(self.registered.values())
                 if not (self.fixture.omit_stderr and key.data[1] == "stderr")]
        if self.fixture.omit_stderr and self.select_count == 2:
            self.fixture.clock.value = self.fixture.deadline
        return [(key, 1) for key in ready]


class TickClock:
    def __init__(self, value=1_000_000_000): self.value = value
    def __call__(self):
        value = self.value
        self.value += 1
        return value


class SamplerSystemFixture:
    def __init__(self, *, bad_type=False, write_error=None, wait_failure=False,
                 partial_write=False, expire_after_write=False, kernel_fault=None,
                 wrong_executable=False, change_group=False, change_session=False,
                 nonzero_status=False, stderr_payload=b"", omit_stderr=False):
        self.pinned = pins()
        self.clock = TickClock()
        self.children, self.popen_calls, self.wait_calls = [], [], []
        self.blocking_calls, self.writer_calls, self.group_calls, self.session_calls = [], [], [], []
        self.records = []
        self.bad_type, self.write_error, self.wait_failure = bad_type, write_error, wait_failure
        self.partial_write, self.expire_after_write = partial_write, expire_after_write
        self.kernel_fault, self.wrong_executable = kernel_fault, wrong_executable
        self.change_group, self.change_session = change_group, change_session
        self.nonzero_status, self.stderr_payload, self.omit_stderr = nonzero_status, stderr_payload, omit_stderr
        self.kernel_reads, self.group_reads, self.session_reads = {}, {}, {}
        self.waits_per_pid = {}
        self.system = SamplerSystem(pinned=self.pinned, boot=BOOT,
            kernel_reader="/private/bin/kernel-reader", popen=self.popen,
            original_type=FakeChild, waitpid=self.waitpid,
            selector_factory=lambda: FakeSelector(self), reader=self.read,
            set_blocking=lambda fd, value: self.blocking_calls.append((fd, value)),
            writer=self.write, pause=lambda _seconds: None, now_ns=self.clock,
            getpgid=self.getpgid, getsid=self.getsid, recorder=self.record,
            env={"PATH": "/usr/bin"})

    def record(self, label, receipt): self.records.append((label, receipt))

    def popen(self, argv, **kwargs):
        self.popen_calls.append((tuple(argv), kwargs))
        child_type = type("WrongChild", (), {}) if self.bad_type else FakeChild
        child = child_type(800 + len(self.children), argv,
                           kwargs.get("stdin") == subprocess.PIPE) if not self.bad_type else child_type()
        if self.bad_type:
            child.pid = 999
            child.stdin = child.stdout = child.stderr = None
        self.children.append(child)
        if self.stderr_payload:
            child.stderr_chunks = [self.stderr_payload, b""]
        return child

    def write(self, fd, data):
        self.writer_calls.append((fd, data))
        child = next(row for row in self.children if row.stdin is not None and row.stdin.fd == fd)
        if self.write_error is not None: raise self.write_error
        child.input_data = data[:-1] if self.partial_write else data
        if self.expire_after_write: self.clock.value = self.deadline + 1
        if self.partial_write: return len(data) - 1
        return len(data)

    def waitpid(self, pid, options):
        self.wait_calls.append((pid, options))
        if self.wait_failure:
            count = self.waits_per_pid.get(pid, 0)
            self.waits_per_pid[pid] = count + 1
            if count == 0: return 0, 0
            self.clock.value = self.deadline
            raise ChildProcessError("wait uncertain")
        if self.nonzero_status: return pid, 1 << 8
        return pid, 0

    def getpgid(self, pid):
        self.group_calls.append(pid)
        count = self.group_reads.get(pid, 0)
        self.group_reads[pid] = count + 1
        if self.change_group and count == 1: return 799
        return 701

    def getsid(self, pid):
        self.session_calls.append(pid)
        count = self.session_reads.get(pid, 0)
        self.session_reads[pid] = count + 1
        if self.change_session and count == 1: return 798
        return 701

    def kernel_bytes(self, pid):
        if pid == 1:
            row = dict(pid=1, parent=0, uid=0, status=1, start_seconds=1,
                       start_microseconds=0, boot=BOOT)
        else:
            role = next(value for value in self.pinned["roles"].values()
                        if value["pid"] == pid)
            count = self.kernel_reads.get(pid, 0)
            self.kernel_reads[pid] = count + 1
            row = dict(pid=pid, parent=role["ppid"], uid=role["uid"], status=2,
                       start_seconds=role["start_seconds"],
                       start_microseconds=role["start_microseconds"], boot=BOOT)
            if self.kernel_fault == "negative_birth": row["start_seconds"] = -1
            if self.kernel_fault == "wrong_boot": row["boot"] = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa"
        return b"D16-KERNEL " + json.dumps(row, separators=(",", ":")).encode() + b"\n"

    def ps_bytes(self):
        rows = []
        for role in self.pinned["roles"].values():
            executable = "/wrong/executable" if self.wrong_executable and role["pid"] == 702 else role["executable"]
            rows.append(f"{role['pid']} {role['ppid']} {role['uid']} {executable}\n")
        return "".join(rows).encode()

    def payload(self, child):
        if child.argv == self.system.kernel:
            pid = int(child.input_data.strip())
            return self.kernel_bytes(pid)
        if child.argv == tuple(PS): return self.ps_bytes()
        if child.argv == self.system.lsof:
            path = self.system.output.encode()
            return b"p702\0\nf5\0aw\0D0x1\0i200\0n" + path + b"\0\n"
        raise AssertionError(child.argv)

    def read(self, fd, _count):
        child = next(row for row in self.children
                     if fd in (row.stdout.fd, row.stderr.fd))
        stream = child.stdout if fd == child.stdout.fd else child.stderr
        queue = stream.child.stdout_chunks
        if queue is None:
            stream.child.stdout_chunks = [self.payload(child), b""]
            queue = stream.child.stdout_chunks
        if fd == child.stderr.fd:
            queue = child.stderr_chunks
        return queue.pop(0) if queue else b""

    def raw_receipts(self):
        return [value for label, value in self.records if label == "sampler-original-raw"]


class SamplerSystemTests(unittest.TestCase):
    def set_deadline(self, fixture): fixture.deadline = fixture.clock.value + 10**9

    def test_role_probe_binds_kernel_ps_and_numeric_bookends_with_exact_raw_framing(self):
        fixture = SamplerSystemFixture()
        self.set_deadline(fixture)
        pin = fixture.pinned["roles"]["writer"]
        observed = fixture.system.role_probe("writer", pin["pid"], fixture.deadline)
        self.assertEqual(observed["role"], pin)
        self.assertTrue(observed["alive"])
        self.assertFalse(observed["zombie"])
        self.assertEqual(fixture.group_calls, [pin["pid"], pin["pid"]])
        self.assertEqual(fixture.session_calls, [pin["pid"], pin["pid"]])
        self.assertEqual(fixture.wait_calls, [(row.pid, os.WNOHANG)
                                              for row in fixture.children])
        self.assertEqual(len(fixture.wait_calls), 3)

        raw = observed["raw"]
        lengths = tuple(int.from_bytes(raw[i:i+4], "big") for i in (0, 4, 8))
        chunks = raw[12:]
        self.assertEqual(sum(lengths), len(chunks))
        first, ps, last = chunks[:lengths[0]], chunks[lengths[0]:lengths[0]+lengths[1]], chunks[-lengths[2]:]
        self.assertEqual(first, last)
        self.assertEqual(ps, fixture.ps_bytes())
        self.assertEqual(fixture.system._io.metadata_serial, 3)
        evidence = fixture.system.evidence()
        self.assertTrue(all(row["wait"] == 0 and type(row["wait_ns"]) is int
            and row["eof"] == {"stdout": True, "stderr": True}
            and set(row["eof_ns"]) == {"stdout", "stderr"}
            and all(type(value) is int for value in row["eof_ns"].values())
            and row["argv"] in (fixture.system.kernel, tuple(PS))
            for row in evidence["records"].values()))
        self.assertTrue(fixture.system.custody_settled())
        raw_receipt_count = len(fixture.raw_receipts())
        fixture.system.evidence()
        self.assertEqual(len(fixture.raw_receipts()), raw_receipt_count)

    def test_exact_command_and_pid_allowlist_and_nineteen_command_sample_shape(self):
        fixture = SamplerSystemFixture()
        self.set_deadline(fixture)
        for _pass in range(2):
            for name, row in fixture.pinned["roles"].items():
                fixture.system.role_probe(name, row["pid"], fixture.deadline)
        self.assertEqual(fixture.system._io.metadata_serial, 18)
        self.assertEqual(fixture.system.lsof[-1], fixture.system.output)
        self.assertEqual(fixture.system._io.config["metadata_argv"],
                         (PS, fixture.system.lsof))
        self.assertNotIn(fixture.system.kernel, fixture.system._io.config["metadata_argv"])
        result = fixture.system.metadata(fixture.system.lsof, fixture.deadline)
        self.assertEqual(result, dict(stdout=(b"p702\0\nf5\0aw\0D0x1\0i200\0n"
            + fixture.system.output.encode() + b"\0\n"), stderr=b"", wait_status=0,
            stdout_eof=True, stderr_eof=True))
        self.assertEqual(fixture.system._io.metadata_serial, 19)
        self.assertEqual({row["role"] for row in fixture.raw_receipts()},
                         {f"metadata_{i}" for i in range(1, 20)})
        self.assertEqual(len(fixture.raw_receipts()), 19)
        evidence = fixture.system.evidence()
        self.assertEqual(evidence["raw_ids"], sorted(f"metadata_{i}" for i in range(1, 20)))
        for role_receipt in fixture.raw_receipts():
            for suffix in ("stdout", "stderr"):
                key = role_receipt["role"] + "_" + suffix
                data = role_receipt[suffix]
                self.assertEqual(evidence["lengths"][key], len(data))
                self.assertEqual(evidence["sha256"][key], hashlib.sha256(data).hexdigest())
        self.assertTrue(all(argv in (fixture.system.kernel, tuple(PS), fixture.system.lsof)
                            for argv, _kwargs in fixture.popen_calls))
        before = len(fixture.popen_calls)
        with self.assertRaises(Refusal):
            fixture.system._capture(fixture.system.kernel, fixture.deadline, b"999\n")
        with self.assertRaises(Refusal):
            fixture.system.metadata(("/usr/sbin/lsof", "-p", "999"), fixture.deadline)
        with self.assertRaises(Refusal):
            fixture.system._io.metadata(fixture.system.kernel, fixture.deadline / 1e9,
                                        input_data=b"702\n")
        self.assertEqual(len(fixture.popen_calls), before)

    def test_boot_probe_is_exact_pid_one_and_checks_registered_boot(self):
        fixture = SamplerSystemFixture()
        self.set_deadline(fixture)
        row = fixture.system.boot_probe(fixture.deadline)
        self.assertEqual(row["pid"], 1)
        self.assertEqual(row["boot"], BOOT)
        self.assertEqual(fixture.writer_calls, [(fixture.children[0].stdin.fd, b"1\n")])

    def test_retained_transcript_preserves_repeated_pid_serials_and_lsof_scope(self):
        fixture = SamplerSystemFixture()
        self.set_deadline(fixture)
        writer = fixture.pinned['roles']['writer']
        fixture.system.role_probe('writer', writer['pid'], fixture.deadline)
        fixture.system.role_probe('writer', writer['pid'], fixture.deadline)
        fixture.system.metadata(fixture.system.lsof, fixture.deadline)

        transcript = fixture.system.retained_transcript()

        self.assertEqual([(row['ordinal'], row['kind'], row['status'])
                          for row in transcript['operations']],
            [(1, 'role_probe', 'complete'), (2, 'role_probe', 'complete'),
             (3, 'metadata', 'complete')])
        self.assertEqual([row['stage'] for row in transcript['requests']],
            ['kernel_before', 'ps', 'kernel_after',
             'kernel_before', 'ps', 'kernel_after', 'lsof'])
        self.assertEqual([row['serial'] for row in transcript['requests']],
                         list(range(1, 8)))
        self.assertEqual([row['operation'] for row in transcript['requests']],
                         [1, 1, 1, 2, 2, 2, 3])
        self.assertEqual([row['input_data'] for row in transcript['requests']],
                         [b'702\n', None, b'702\n', b'702\n', None,
                          b'702\n', None])
        self.assertEqual([row['argv'] for row in transcript['requests'][:3]],
            [fixture.system.kernel, tuple(PS), fixture.system.kernel])
        self.assertEqual([row['stage'] for row in transcript['native_records']],
                         ['native_before', 'native_after'] * 2)
        self.assertEqual([row['operation'] for row in transcript['native_records']],
                         [1, 1, 2, 2])
        self.assertEqual(set(transcript['raw_streams']),
                         {f'metadata_{index}_{stream}'
                          for index in range(1, 8)
                          for stream in ('stdout', 'stderr')})
        self.assertEqual(transcript['raw_streams']['metadata_1_stdout'],
                         fixture.kernel_bytes(702))

        # Each export is detached from the active registry and its raw buffers.
        transcript['operations'][0]['status'] = 'changed'
        transcript['requests'][0]['input_data'] = b'999\n'
        transcript['raw_streams']['metadata_1_stdout'] = b'changed'
        again = fixture.system.retained_transcript()
        self.assertEqual(again['operations'][0]['status'], 'complete')
        self.assertEqual(again['requests'][0]['input_data'], b'702\n')
        self.assertEqual(again['raw_streams']['metadata_1_stdout'],
                         fixture.kernel_bytes(702))

        evidence = fixture.system.evidence()
        self.assertEqual(set(evidence), {'blocked', 'records', 'raw_ids', 'lengths',
            'sha256', 'wait_uncertain', 'loss', 'acquisitions'})
        command_receipts = [receipt for label, receipt in fixture.records
                            if label == 'sampler-system-evidence']
        self.assertTrue(command_receipts)
        self.assertTrue(all(not {'operations', 'requests', 'native_records', 'raw_streams'}
                            .intersection(receipt) for receipt in command_receipts))

    def test_partial_kernel_request_is_exported_uncertain_without_completion(self):
        fixture = SamplerSystemFixture(partial_write=True)
        self.set_deadline(fixture)
        with self.assertRaises(Refusal):
            fixture.system.role_probe('writer', 702, fixture.deadline)

        transcript = fixture.system.retained_transcript()

        self.assertEqual(transcript['operations'][0]['status'], 'uncertain')
        self.assertEqual(transcript['requests'][0]['status'], 'uncertain')
        self.assertEqual(transcript['requests'][0]['input_data'], b'702\n')
        self.assertEqual(transcript['requests'][0]['serial'], 1)
        self.assertTrue(fixture.system.evidence()['blocked'])
        evidence_receipts = [receipt for label, receipt in fixture.records
                             if label == 'sampler-system-evidence']
        self.assertTrue(evidence_receipts)
        self.assertTrue(all('requests' not in receipt for receipt in evidence_receipts))

    def test_deadline_refusal_has_null_association_and_next_attempt_uses_same_serial(self):
        fixture = SamplerSystemFixture()
        self.set_deadline(fixture)
        writer = fixture.pinned['roles']['writer']
        with self.assertRaisesRegex(Refusal, 'deadline'):
            fixture.system.role_probe('writer', writer['pid'], fixture.clock.value - 1)

        stopped = fixture.system.retained_transcript()
        self.assertEqual(stopped['operations'][0]['status'], 'uncertain')
        self.assertEqual(stopped['requests'], [dict(serial=None, role=None, operation=1,
            stage='kernel_before', argv=fixture.system.kernel, input_data=b'702\n',
            status='not_started')])
        self.assertEqual(fixture.children, [])

        self.set_deadline(fixture)
        fixture.system.role_probe('writer', writer['pid'], fixture.deadline)
        resumed = fixture.system.retained_transcript()
        self.assertEqual([(row['ordinal'], row['status']) for row in resumed['operations']],
                         [(1, 'uncertain'), (2, 'complete')])
        self.assertEqual([(row['serial'], row['role'], row['status'])
                          for row in resumed['requests']],
            [(None, None, 'not_started'), (1, 'metadata_1', 'complete'),
             (2, 'metadata_2', 'complete'), (3, 'metadata_3', 'complete')])
        self.assertEqual(len(fixture.children), 3)

    def test_metadata_cap_refusal_retains_null_serial_and_role(self):
        fixture = SamplerSystemFixture()
        self.set_deadline(fixture)
        fixture.system._io.metadata_serial = 256

        with self.assertRaisesRegex(Refusal, 'command_cap'):
            fixture.system.metadata(fixture.system.lsof, fixture.deadline)

        transcript = fixture.system.retained_transcript()
        self.assertEqual(transcript['operations'], [dict(ordinal=1, kind='metadata',
                                                           status='uncertain')])
        self.assertEqual(transcript['requests'], [dict(serial=None, role=None, operation=1,
            stage='lsof', argv=fixture.system.lsof, input_data=None, status='not_started')])
        self.assertEqual(fixture.children, [])

    def test_command_recorder_failure_does_not_mark_request_or_operation_complete(self):
        fixture = SamplerSystemFixture()
        self.set_deadline(fixture)
        original = fixture.record

        def fail_final_command(label, receipt):
            original(label, receipt)
            if label == 'sampler-command':
                raise OSError('recorder failed')

        fixture.system.recorder = fail_final_command
        with self.assertRaisesRegex(OSError, 'recorder failed'):
            fixture.system.metadata(fixture.system.lsof, fixture.deadline)

        transcript = fixture.system.retained_transcript()
        self.assertEqual(transcript['operations'][0]['status'], 'uncertain')
        self.assertEqual(transcript['requests'][0]['status'], 'uncertain')
        self.assertEqual(transcript['requests'][0]['serial'], 1)
        self.assertEqual(transcript['requests'][0]['role'], 'metadata_1')
        self.assertEqual(fixture.system._io.registry['metadata_1']['wait'], 0)
        self.assertEqual(fixture.system._io.registry['metadata_1']['eof'],
                         {'stdout': True, 'stderr': True})

    def test_final_deadline_failure_does_not_mark_capture_complete(self):
        fixture = SamplerSystemFixture()
        self.set_deadline(fixture)
        original_deadline = fixture.system._deadline
        calls = 0

        def fail_final_deadline(deadline_ns):
            nonlocal calls
            calls += 1
            result = original_deadline(deadline_ns)
            if calls == 4:
                raise Refusal('sampler_system_deadline')
            return result

        fixture.system._deadline = fail_final_deadline
        with self.assertRaisesRegex(Refusal, 'deadline'):
            fixture.system.metadata(fixture.system.lsof, fixture.deadline)

        transcript = fixture.system.retained_transcript()
        self.assertEqual(calls, 4)
        self.assertEqual(transcript['operations'][0]['status'], 'uncertain')
        self.assertEqual(transcript['requests'][0]['status'], 'uncertain')
        self.assertEqual(transcript['requests'][0]['serial'], 1)
        self.assertEqual(fixture.system._io.registry['metadata_1']['wait'], 0)

    def test_raw_acquisition_survives_wait_uncertainty_without_replacement(self):
        fixture = SamplerSystemFixture(wait_failure=True)
        self.set_deadline(fixture)
        with self.assertRaises(Refusal):
            fixture.system._kernel(702, fixture.deadline)
        evidence = fixture.system.evidence()
        self.assertTrue(evidence["blocked"])
        self.assertEqual(len(fixture.system.acquisitions), 1)
        entry = fixture.system.acquisitions[0]
        self.assertIs(entry["raw"], fixture.children[0])
        self.assertIs(entry["wrapper"], fixture.system._io.registry["metadata_1"]["process"])
        self.assertIn("metadata_1", evidence["wait_uncertain"])
        raw_receipt = fixture.raw_receipts()
        self.assertEqual([row["role"] for row in raw_receipt], ["metadata_1"])
        self.assertGreater(len(raw_receipt[0]["stdout"]), 0)
        before = len(fixture.popen_calls)
        with self.assertRaises(Refusal):
            fixture.system._kernel(702, fixture.deadline)
        self.assertEqual(len(fixture.popen_calls), before)
        self.assertEqual(len(fixture.raw_receipts()), 1)

    def test_raw_handle_is_retained_when_native_wait_wrapper_construction_fails(self):
        fixture = SamplerSystemFixture(bad_type=True)
        self.set_deadline(fixture)
        with self.assertRaises(CustodyError):
            fixture.system._kernel(702, fixture.deadline)
        evidence = fixture.system.evidence()
        self.assertTrue(evidence["blocked"])
        self.assertEqual(len(fixture.system.acquisitions), 1)
        entry = fixture.system.acquisitions[0]
        self.assertIs(entry["raw"], fixture.children[0])
        self.assertIsNone(entry["wrapper"])
        self.assertIsNotNone(entry["error"])
        acquisition = fixture.system.evidence()["acquisitions"][0]
        self.assertEqual(acquisition["raw_pid"], fixture.children[0].pid)
        self.assertLessEqual(len(acquisition["error"]["reason"]), 512)
        self.assertEqual(fixture.raw_receipts(), [])
        before = len(fixture.popen_calls)
        with self.assertRaises(Refusal): fixture.system._kernel(702, fixture.deadline)
        self.assertEqual(len(fixture.popen_calls), before)

    def test_kernel_stdin_interruption_does_not_close_or_retry_original(self):
        interruption = KeyboardInterrupt("kernel input interrupted")
        fixture = SamplerSystemFixture(write_error=interruption)
        self.set_deadline(fixture)
        with self.assertRaises(KeyboardInterrupt) as caught:
            fixture.system._kernel(702, fixture.deadline)
        self.assertIs(caught.exception, interruption)
        child = fixture.children[0]
        self.assertFalse(child.stdin.closed)
        self.assertEqual(len(fixture.popen_calls), 1)
        self.assertTrue(fixture.system.blocked)
        self.assertIs(fixture.system.interruption, interruption)
        effects_at_stop = (len(fixture.writer_calls), len(fixture.wait_calls),
                           len(fixture.records), len(fixture.popen_calls))
        with self.assertRaises(KeyboardInterrupt) as second:
            fixture.system._kernel(702, fixture.deadline)
        self.assertIs(second.exception, interruption)
        self.assertEqual((len(fixture.writer_calls), len(fixture.wait_calls),
                          len(fixture.records), len(fixture.popen_calls)), effects_at_stop)

    def test_negative_birth_and_wrong_boot_are_refused_with_original_receipts(self):
        for fault in ("negative_birth", "wrong_boot"):
            with self.subTest(fault=fault):
                fixture = SamplerSystemFixture(kernel_fault=fault)
                self.set_deadline(fixture)
                with self.assertRaises(Refusal):
                    fixture.system.role_probe("writer", 702, fixture.deadline)
                self.assertEqual(len(fixture.popen_calls), 1)
                evidence = fixture.system.evidence()
                self.assertEqual(len(evidence["records"]), 1)
                record = evidence["records"]["metadata_1"]
                self.assertEqual(record["wait"], 0)
                self.assertEqual(record["eof"], {"stdout": True, "stderr": True})
                raw_receipts = fixture.raw_receipts()
                self.assertEqual(len(raw_receipts), 1)
                self.assertEqual(raw_receipts[0]["role"], "metadata_1")
                self.assertGreater(len(raw_receipts[0]["stdout"]), 0)
                self.assertEqual(evidence["raw_ids"], ["metadata_1"])

    def test_ps_path_and_native_topology_changes_refuse_after_owned_settlement(self):
        for option in ({"wrong_executable": True}, {"change_group": True},
                       {"change_session": True}):
            with self.subTest(option=option):
                fixture = SamplerSystemFixture(**option)
                self.set_deadline(fixture)
                with self.assertRaises(Refusal):
                    fixture.system.role_probe("writer", 702, fixture.deadline)
                self.assertEqual(len(fixture.popen_calls), 3)
                self.assertEqual(fixture.system._io.metadata_serial, 3)
                self.assertTrue(all(row["wait"] == 0
                    and row["eof"] == {"stdout": True, "stderr": True}
                    for row in fixture.system.evidence()["records"].values()))
                self.assertEqual(len(fixture.system.acquisitions), 3)

    def test_role_raw_framing_cap_refuses_without_replacing_settled_originals(self):
        fixture = SamplerSystemFixture()
        self.set_deadline(fixture)
        with mock.patch.object(sampler_system_module, "ROLE_RAW_CAP", 1):
            with self.assertRaisesRegex(Refusal, "raw_cap"):
                fixture.system.role_probe("writer", 702, fixture.deadline)
        self.assertEqual(fixture.system._io.metadata_serial, 3)
        self.assertEqual(len(fixture.system.acquisitions), 3)
        self.assertTrue(fixture.system.custody_settled())

    def test_partial_stdin_and_deadline_expiry_keep_original_without_retry(self):
        for option in ({"partial_write": True}, {"expire_after_write": True}):
            with self.subTest(option=option):
                fixture = SamplerSystemFixture(**option)
                self.set_deadline(fixture)
                with self.assertRaises(Refusal):
                    fixture.system._kernel(702, fixture.deadline)
                self.assertTrue(fixture.system.blocked)
                self.assertEqual(len(fixture.popen_calls), 1)
                child = fixture.children[0]
                self.assertIs(fixture.system.acquisitions[0]["raw"], child)
                self.assertIsNotNone(fixture.system.acquisitions[0]["wrapper"])
                if option.get("partial_write"):
                    self.assertFalse(child.stdin.closed)
                    self.assertEqual(fixture.writer_calls[0][1], b"702\n")
                before = len(fixture.popen_calls)
                with self.assertRaises(Refusal): fixture.system._kernel(702, fixture.deadline)
                self.assertEqual(len(fixture.popen_calls), before)

    def test_already_expired_deadline_refuses_before_any_process_call(self):
        fixture = SamplerSystemFixture()
        fixture.deadline = fixture.clock.value - 1
        with self.assertRaises(Refusal):
            fixture.system.role_probe("writer", 702, fixture.deadline)
        self.assertEqual(fixture.popen_calls, [])

    def test_positive_kernel_stdout_is_rejected_for_nonzero_stderr_or_one_sided_eof(self):
        for option in ({"nonzero_status": True}, {"stderr_payload": b"warning\n"},
                       {"omit_stderr": True}):
            with self.subTest(option=option):
                fixture = SamplerSystemFixture(**option)
                self.set_deadline(fixture)
                with self.assertRaises(Refusal):
                    fixture.system._kernel(702, fixture.deadline)
                self.assertEqual(len(fixture.popen_calls), 1)
                raw = fixture.raw_receipts()
                self.assertEqual(len(raw), 1)
                self.assertEqual(raw[0]["role"], "metadata_1")
                self.assertTrue(raw[0]["stdout"].startswith(b"D16-KERNEL "))
                record = fixture.system.evidence()["records"]["metadata_1"]
                self.assertEqual(len(fixture.raw_receipts()), 1)
                if option.get("nonzero_status"):
                    self.assertEqual(record["wait"], 1)
                    self.assertEqual(record["eof"], {"stdout": True, "stderr": True})
                elif option.get("stderr_payload"):
                    self.assertEqual(raw[0]["stderr"], b"warning\n")
                else:
                    self.assertEqual(record["wait"], 0)
                    self.assertTrue(record["eof"]["stdout"])
                    self.assertFalse(record["eof"]["stderr"])
                    self.assertTrue(fixture.system.blocked)


if __name__ == "__main__":
    unittest.main()
