"""Fake-only validation of the ignored kernel-record metadata probe."""

import json
import unittest

from d16_runtime.pid_trace_host import Refusal
from d16_runtime.pid_trace_kernel import argv, decode, read


BOOT = "34b11da5-8cfc-4f92-a0c0-ae2720af621a"


def record(pid=456):
    return dict(pid=pid, parent=100, uid=503, status=2, start_seconds=1234,
                start_microseconds=456789, boot=BOOT)


def frame(value):
    return ("D16-KERNEL " + json.dumps(value, separators=(",", ":")) + "\n").encode()


class FakeIO:
    def __init__(self, data):
        self.config = {"kernel_reader": "/tmp/pinned-test-binary"}
        self.data = data
        self.calls = []

    def metadata(self, command, deadline, *, input_data):
        self.calls.append((command, deadline, input_data))
        return self.data


class KernelProbeTests(unittest.TestCase):
    def test_libtest_noise_and_single_matching_frame_decode(self):
        value = decode(b"test ignored ... ignored\n" + frame(record()), 456)
        self.assertEqual(value, record())

    def test_unknown_is_refusal_and_never_an_absence_record(self):
        unknown = b'\nD16-KERNEL {"unknown":"unavailable"}\n'
        with self.assertRaises(Refusal):
            decode(unknown, 456)

    def test_duplicate_multiple_wrong_pid_and_hostile_fields_refuse(self):
        duplicate = b'D16-KERNEL {"pid":456,"pid":456}\n'
        values = (
            duplicate,
            frame(record()) + frame(record()),
            frame(record(457)),
            frame(dict(record(), uid=True)),
            frame(dict(record(), status=0)),
            frame(dict(record(), start_microseconds=1_000_000)),
            frame(dict(record(), boot=BOOT.upper())),
        )
        for data in values:
            with self.subTest(data=data):
                with self.assertRaises(Refusal):
                    decode(data, 456)

    def test_request_uses_fixed_argv_and_bounded_ascii_pid_stdin(self):
        io = FakeIO(frame(record()))
        self.assertEqual(read(io, 456, 9.5), record())
        command, deadline, stdin = io.calls[0]
        self.assertEqual(command, argv("/tmp/pinned-test-binary"))
        self.assertEqual(stdin, b"456\n")
        self.assertEqual(deadline, 9.5)
        self.assertEqual(command, [
            "/tmp/pinned-test-binary", "--exact",
            "task_runtime::caller::kernel_reader::pid_trace_probe::d16_pid_trace_record",
            "--ignored", "--nocapture", "--test-threads=1", "--color=never",
        ])

    def test_invalid_request_never_calls_metadata(self):
        io = FakeIO(frame(record()))
        for pid in (True, 0, -1, 2_147_483_648):
            with self.subTest(pid=pid):
                with self.assertRaises(Refusal):
                    read(io, pid, 1.0)
        self.assertEqual(io.calls, [])


if __name__ == "__main__":
    unittest.main()
