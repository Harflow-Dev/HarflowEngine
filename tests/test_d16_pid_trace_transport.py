"""Fake-only custody and transport bounds for PID trace host adapters."""

import unittest
from collections import deque
from types import SimpleNamespace
from unittest.mock import patch

from d16_runtime.pid_trace_host import Refusal
from d16_runtime.pid_trace_transport import HostTransport
from d16_runtime.pid_trace_observations import inventory, parse_lsof
from d16_runtime.pid_trace_calibration import Calibration


class Clock:
    def __init__(self):
        self.value = 0.0
        self.steps = 0

    def __call__(self):
        return self.value

    def advance(self, amount=0.01):
        self.steps += 1
        if self.steps > 80:
            raise AssertionError("fake clock iteration guard")
        self.value += amount


class Pipe:
    def __init__(self, number, chunks=(), eof=False):
        self.number = number
        self.chunks = deque(chunks)
        self.eof = eof
        self.closed = False

    def fileno(self):
        return self.number

    def close(self):
        self.closed = True


class Child:
    def __init__(self, pid, chunks=(), status=None):
        self.pid = pid
        self.stdin = Pipe(pid * 10 + 0)
        if isinstance(chunks, dict):
            self.stdout = Pipe(pid * 10 + 1, chunks.get("stdout", ()), chunks.get("stdout_eof", False))
            self.stderr = Pipe(pid * 10 + 2, chunks.get("stderr", ()), chunks.get("stderr_eof", False))
        else:
            self.stdout = Pipe(pid * 10 + 1, chunks[:1])
            self.stderr = Pipe(pid * 10 + 2, chunks[1:])
        self.status = status
        self.poll_calls = 0

    def poll(self):
        self.poll_calls += 1
        if self.poll_calls > 100:
            raise AssertionError("fake process poll iteration guard")
        return self.status


class Key:
    def __init__(self, stream, data):
        self.fileobj = stream
        self.data = data


class Selector:
    def __init__(self, clock, *, limit=16):
        self.clock = clock
        self.entries = {}
        self.limit = limit
        self.select_calls = 0

    def register(self, stream, _events, data):
        if stream.number in self.entries:
            raise AssertionError("duplicate fake descriptor registration")
        self.entries[stream.number] = Key(stream, data)

    def unregister(self, stream):
        del self.entries[stream.number]

    def select(self, timeout):
        self.select_calls += 1
        if self.select_calls > 80:
            raise AssertionError("fake selector iteration guard")
        ready = []
        for number, key in list(self.entries.items()):
            pipe = key.fileobj
            if pipe.chunks or pipe.eof:
                ready.append((key, 1))
                if len(ready) == self.limit:
                    break
        if not ready:
            self.clock.advance(max(timeout, 0.001))
        return ready


class Harness:
    def __init__(self, *, child_chunks=(), child_status=None, selector_limit=16):
        self.clock = Clock()
        self.children = []
        self.child_chunks = deque(child_chunks)
        self.child_status = child_status
        self.selector = Selector(self.clock, limit=selector_limit)
        self.fail_selector_registration = False
        self.fail_journal = False

    def popen(self, _argv, **_kwargs):
        if len(self.children) >= 8:
            raise AssertionError("fake child growth guard")
        chunks = self.child_chunks.popleft() if self.child_chunks else ()
        child = Child(400 + len(self.children), chunks, self.child_status)
        self.children.append(child)
        return child

    def selector_factory(self):
        return self.selector

    def set_blocking(self, _fd, _value):
        return None

    def read(self, fd, _size):
        for child in self.children:
            for pipe in (child.stdout, child.stderr):
                if pipe.number == fd:
                    return pipe.chunks.popleft() if pipe.chunks else b""
        raise AssertionError("read from unregistered fake descriptor")

    def journal(self, _record):
        if self.fail_journal:
            raise OSError("injected journal failure")

    def transport(self, *, observer=None, raw_sink=None):
        return HostTransport(
            dict(helper_argv=("helper",), trace_argv=("trace", "PID"), cwd="/fake",
                 env={}, metadata_argv=[("stat", "--case")]),
            popen=self.popen, selector_factory=self.selector_factory,
            clock=self.clock, reader=self.read, set_blocking=self.set_blocking,
            observer=observer, journal=self.journal, raw_sink=raw_sink,
        )


class HostTransportTests(unittest.TestCase):
    def test_postspawn_journal_and_selector_failures_keep_registered_original(self):
        for failure in ("journal", "selector"):
            with self.subTest(failure=failure):
                harness = Harness()
                transport = harness.transport()
                if failure == "journal":
                    harness.fail_journal = True
                else:
                    original_register = harness.selector.register

                    def fail_register(stream, events, data):
                        raise OSError("injected selector failure")

                    harness.selector.register = fail_register
                with self.assertRaises((OSError, Refusal)):
                    transport.start_helper()
                self.assertEqual(len(harness.children), 1)
                self.assertIn("helper", transport.registry)
                self.assertIs(transport.registry["helper"]["process"], harness.children[0])
                self.assertEqual(transport.registry["helper"]["pid"], harness.children[0].pid)
                if failure == "selector":
                    harness.selector.register = original_register

    def test_metadata_timeout_retains_one_original_across_repeated_calls(self):
        harness = Harness()
        transport = harness.transport()
        deadline = 0.04
        with self.assertRaises(Refusal):
            transport.metadata(("stat", "--case"), deadline)
        self.assertIsNotNone(transport.metadata_role)
        with self.assertRaises(Refusal):
            transport.metadata(("stat", "--case"), deadline + 0.02)
        self.assertEqual(len(harness.children), 1)
        self.assertEqual(transport.metadata_role, "metadata_1")

    def test_metadata_wait_drains_other_child_stream_fairly(self):
        harness = Harness(child_chunks=((), (b"trace-data",), (b"metadata",)))
        transport = harness.transport()
        transport.start_helper()
        transport.start_trace(("trace", "400"))
        # Trace bytes are ready while metadata has no output and remains unsettled.
        with self.assertRaises(Refusal):
            transport.metadata(("stat", "--case"), 0.025)
        self.assertEqual(len(harness.children), 3)
        self.assertTrue(any(event.get("stream") == "trace_stdout"
                            for event in transport.events))

    def test_raw_and_event_retention_overruns_are_sticky_and_bounded(self):
        harness = Harness(child_chunks=((), (b"y" * 32,)))
        transport = harness.transport()
        transport.start_helper()
        transport.start_trace(("trace", "400"))
        transport.raw["trace_stdout"] = bytearray(b"x" * 262144)
        transport._read("trace", "stdout", harness.children[1].stdout)
        self.assertEqual(transport.loss, "raw_byte_cap")
        self.assertLessEqual(len(transport.raw["trace_stdout"]), 262144)
        queue_transport = Harness().transport()
        for index in range(80):
            queue_transport._queue(dict(stream="trace_stdout", data=str(index).encode()))
        self.assertLessEqual(len(queue_transport.events), 64)
        self.assertEqual(queue_transport.loss, "event_queue_cap")

    def test_raw_sink_receives_only_retained_prefix_and_failure_keeps_event(self):
        seen = []
        harness = Harness(child_chunks=((), (b"abcdef",)))
        transport = harness.transport(raw_sink=lambda name, data: seen.append((name, data)))
        transport.start_helper()
        transport.start_trace(("trace", "400"))
        transport._read("trace", "stdout", harness.children[1].stdout)
        self.assertEqual(seen, [("trace_stdout", b"abcdef")])

        failed = Harness(child_chunks=((), (b"abcdef",)))
        broken = failed.transport(raw_sink=lambda _name, _data: (_ for _ in ()).throw(
            OSError("injected raw sink failure")))
        broken.start_helper()
        broken.start_trace(("trace", "400"))
        with self.assertRaises(OSError):
            broken._read("trace", "stdout", failed.children[1].stdout)
        self.assertEqual(broken.loss, "raw_sink_failed")
        self.assertEqual(list(broken.events), [dict(stream="trace_stdout", data=b"abcdef")])

    def test_raw_sink_observes_only_available_prefix_at_raw_byte_limit(self):
        seen = []
        harness = Harness(child_chunks=((), (b"xyz",)))
        transport = harness.transport(raw_sink=lambda name, data: seen.append((name, data)))
        transport.start_helper()
        transport.start_trace(("trace", "400"))
        transport.raw["trace_stdout"] = bytearray(b"r" * 262143)
        transport._read("trace", "stdout", harness.children[1].stdout)
        self.assertEqual(seen, [("trace_stdout", b"x")])
        self.assertEqual(transport.loss, "raw_byte_cap")

    def test_data_and_eof_order_requires_observed_empty_read(self):
        harness = Harness(child_chunks=((), (b"last-bytes",)))
        transport = harness.transport()
        transport.start_helper()
        transport.start_trace(("trace", "400"))
        pipe = harness.children[1].stdout
        transport._read("trace", "stdout", pipe)
        self.assertEqual(transport.poll(0.0), [dict(stream="trace_stdout", data=b"last-bytes")])
        self.assertFalse(transport.registry["trace"]["eof"]["stdout"])
        transport._read("trace", "stdout", pipe)
        self.assertEqual(transport.poll(0.0), [dict(stream="trace_stdout", eof=True)])
        self.assertTrue(transport.registry["trace"]["eof"]["stdout"])
        self.assertTrue(pipe.closed)
        self.assertIs(transport.registry["trace"]["process"], harness.children[1])

    def test_eof_journal_failure_closes_stream_but_retains_original_registry(self):
        harness = Harness()
        transport = harness.transport()
        transport.start_helper()
        transport.start_trace(("trace", "400"))
        pipe = harness.children[1].stdout
        harness.fail_journal = True
        with self.assertRaises(OSError):
            transport._read("trace", "stdout", pipe)
        self.assertTrue(pipe.closed)
        self.assertTrue(transport.registry["trace"]["eof"]["stdout"])
        self.assertIs(transport.registry["trace"]["process"], harness.children[1])

    def test_poll_preserves_queued_data_before_observed_eof(self):
        harness = Harness(child_chunks=((),
            dict(stdout=(b"first", b"second"), stdout_eof=True)))
        transport = harness.transport()
        transport.start_helper()
        transport.start_trace(("trace", "400"))
        delivered = []
        for _ in range(8):
            batch = transport.poll(1.0)
            delivered.extend(batch)
            if any(item.get("eof") for item in delivered):
                break
        self.assertEqual([item.get("data") for item in delivered if "data" in item],
                         [b"first", b"second"])
        self.assertEqual([item for item in delivered if item.get("eof")],
                         [dict(stream="trace_stdout", eof=True)])

    def test_metadata_capture_accepts_multiple_bounded_chunks_above_one_read(self):
        payload = b"m" * 8192
        harness = Harness(child_chunks=(dict(stdout=(payload[:4096], payload[4096:]),
                                              stdout_eof=True, stderr_eof=True),),
                          child_status=0)
        transport = harness.transport()
        self.assertEqual(transport.metadata(("stat", "--case"), 1.0), payload)
        self.assertEqual(transport.metadata_role, None)
        self.assertTrue(transport.custody_settled())

    def test_metadata_final_wait_past_deadline_refuses_even_after_eof(self):
        harness = Harness(child_chunks=(dict(stdout=(b"ok",), stdout_eof=True,
                                              stderr_eof=True),), child_status=0)
        transport = harness.transport()
        original_read = transport.reader

        def overrun_read(fd, size):
            value = original_read(fd, size)
            if value == b"":
                harness.clock.value = 2.0
            return value

        transport.reader = overrun_read
        with self.assertRaises(Refusal):
            transport.metadata(("stat", "--case"), 1.0)
        self.assertIn("metadata_1", transport.registry)
        self.assertEqual(transport.metadata_role, "metadata_1")

    def test_postspawn_failure_never_synthesizes_eof_or_settlement(self):
        harness = Harness()
        transport = harness.transport()
        transport.start_helper()
        harness.fail_journal = True
        with self.assertRaises(OSError):
            transport.start_trace(("trace", "400"))
        record = transport.registry["trace"]
        self.assertFalse(any(record["eof"].values()))
        self.assertFalse(transport.custody_settled())

    def test_supervisor_recovers_postspawn_registry_without_inventing_eof(self):
        class BoundedStop(BaseException):
            pass

        harness = Harness()
        transport = harness.transport()
        calibration = Calibration(transport, clock=harness.clock, wall=harness.clock)
        transport.start_helper()
        harness.fail_journal = True
        with self.assertRaises(OSError) as caught:
            transport.start_trace(("trace", "400"))
        calibration.trace = None
        transport.pause = lambda _seconds: (_ for _ in ()).throw(BoundedStop())
        with self.assertRaises(BoundedStop):
            calibration.preserve(caught.exception)
        self.assertEqual(calibration.helper, dict(pid=400))
        self.assertEqual(calibration.trace, dict(pid=401))
        self.assertFalse(any(calibration.streams[name].eof for name in (
            "helper_stdout", "helper_stderr", "trace_stdout", "trace_stderr")))
        self.assertFalse(transport.custody_settled())

    def test_metadata_child_is_part_of_custody_until_wait_and_both_eofs(self):
        harness = Harness(child_status=0)
        transport = harness.transport()
        with self.assertRaises(Refusal):
            transport.metadata(("stat", "--case"), 0.01)
        self.assertIn("metadata_1", transport.registry)
        self.assertFalse(transport.custody_settled())

    def test_lsof_parser_requires_exact_requested_shape_and_rejects_hostile_fields(self):
        valid = b"p456\nf3\nau\nD0x1000001\ni709\nn/private/tmp/case/target\n"
        parsed = parse_lsof(valid, 456, (3,))
        self.assertEqual(parsed[3], dict(fd=3, access="u", device=0x1000001,
                                         inode=709, path="/private/tmp/case/target"))
        hostile = (
            valid + b"\nf4\na u\nD0x1\ni710\nn/private/tmp/other\n",
            valid.replace(b"D0x1000001", b"D0xzz"),
            valid.replace(b"au", b"au\nar"),
            valid.replace(b"n/private/tmp/case/target", b"nrelative"),
            valid.replace(b"p456", b"p457"),
        )
        for raw in hostile:
            with self.subTest(raw=raw):
                with self.assertRaises(Refusal):
                    parse_lsof(raw, 456, (3,))

    def test_inventory_uses_nofollow_dirfd_inspection_and_closes_on_failure(self):
        case = "/private/tmp/case"
        paths = dict(target=case + "/target", lease=case + "/lease")
        root = SimpleNamespace(st_dev=9, st_ino=20)
        item = SimpleNamespace(st_mode=0o100600, st_dev=9, st_ino=21)
        calls = []

        def opener(path, flags):
            calls.append(("open", path, flags))
            return 88

        def fstat(fd):
            self.assertEqual(fd, 88)
            return root

        def statter(path, **kwargs):
            calls.append(("stat", path, kwargs))
            if path == case:
                return root
            return item

        def closer(fd):
            calls.append(("close", fd))

        with patch("d16_runtime.pid_trace_observations.os.path.realpath", return_value=case):
            value = inventory(case, paths, opener=opener, closer=closer,
                              statter=statter, fstat=fstat)
        self.assertEqual(value["target"]["inode"], 21)
        self.assertTrue(calls[0][2] & __import__("os").O_NOFOLLOW)
        self.assertEqual(calls[1][2], dict(dir_fd=88, follow_symlinks=False))
        self.assertEqual(calls[-1], ("close", 88))

        def bad_statter(_path, **_kwargs):
            raise OSError("injected inventory race")

        calls.clear()
        with patch("d16_runtime.pid_trace_observations.os.path.realpath", return_value=case):
            with self.assertRaises(OSError):
                inventory(case, paths, opener=opener, closer=closer,
                          statter=bad_statter, fstat=fstat)
        self.assertEqual(calls[-1], ("close", 88))

    def test_journal_retention_is_bounded_with_overflow_accounted(self):
        transport = Harness().transport()
        for index in range(2048):
            transport.journal(dict(event="bounded", index=index))
        self.assertEqual(len(transport.records), 256)
        self.assertEqual(transport.record_overflow, 1792)
        with self.assertRaises(Refusal):
            transport.journal(dict(event="sink_cap"))
        self.assertTrue(transport.journal_failed)
if __name__ == "__main__":
    unittest.main()
