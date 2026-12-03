"""Regressions for the offline D16 trace producer verifier."""

import hashlib
import unittest
from datetime import datetime, timezone

from d16_runtime import fault_trace_producer, fault_trace_projection


PID = 64385
BOOT = "34b11da5-8cfc-4f92-a0c0-ae2720af621a"
BASE = (22 * 3600 + 46 * 60 + 55) * 1_000_000
PATH = "/private/tmp/d16-witness/ready"
NONCE = "a" * 32
ARGV = [
    "/usr/bin/sudo", "-n", "/usr/bin/fs_usage", "-w", "-f", "filesys",
    "-t", "5", str(PID),
]


def stamp(delta):
    value = BASE + delta
    hour, value = divmod(value, 3_600_000_000)
    minute, value = divmod(value, 60_000_000)
    second, microsecond = divmod(value, 1_000_000)
    return f"{hour:02}:{minute:02}:{second:02}.{microsecond:06}"


def write_row(delta, fd=3, result="B=0x10"):
    return (f"{stamp(delta)}  write             F={fd:<4} {result:<8} "
            "0.000001   Python.2602912\n").encode("ascii")


def other_row(delta, op, detail):
    return f"{stamp(delta)}  {op:<17} {detail}\n".encode("ascii")


def decoded(raw, index, kind, op, *, fd=None, path=None, errno=None, pid=PID):
    text = raw.decode("ascii")
    pieces = text.split()
    clock = pieces[0]
    daytime, fraction = clock.split(".")
    hour, minute, second = map(int, daytime.split(":"))
    microsecond = int(fraction)
    timestamp = ((hour * 60 + minute) * 60 + second) * 1_000_000 + microsecond
    return {
        "index": index,
        "sha256": hashlib.sha256(raw).hexdigest(),
        "timestamp_us": timestamp,
        "kind": kind,
        "pid": pid,
        "op": op,
        "fd": fd,
        "path": path,
        "errno": errno,
    }


def identity(fd=3, *, writable=True):
    return {
        "pid": PID,
        "uid": 503,
        "boot": BOOT,
        "start_seconds": 1764715614,
        "start_microseconds": 123456,
        "executable": "/usr/bin/python3",
        "fd": fd,
        "writable": writable,
        "path": "/private/tmp/d16-witness/stdout.raw",
        "device": 16777233,
        "inode": 709792833,
    }


def access(fd=3, mode="w"):
    return {"pid": PID, "fd": fd, "mode": mode, "evidence_source": "lsof-field-a"}


def clock_sample(delta, monotonic):
    day = datetime(2025, 12, 2, tzinfo=timezone.utc).timestamp()
    return {
        "wall_epoch_us": int(day * 1_000_000) + BASE + delta,
        "monotonic_us": monotonic,
        "utc_offset_minutes": 0,
    }


def full_document():
    readiness = other_row(99_000, "open", "F=9")
    output = write_row(106_000)
    rows = [
        decoded(readiness, 0, "readiness", "open", fd=9, path=PATH, errno=0),
        decoded(output, 1, "write", "write", fd=3),
    ]
    raw = readiness + output
    start = clock_sample(90_000, 1_000_000)
    release = clock_sample(103_000, 1_013_000)
    terminal = clock_sample(110_000, 1_020_000)
    end = clock_sample(120_000, 1_030_000)
    stdout_digest = hashlib.sha256(raw).hexdigest()
    value = {
        "capture": {
            "argv": ARGV.copy(),
            "raw_stdout": raw,
            "stderr": b"",
            "exit_code": 0,
            "timed_out": False,
            "truncated": False,
            "drop_count": 0,
            "collector_status": "complete",
        },
        "rows": rows,
        "registered": identity(),
        "before": identity(),
        "after": identity(),
        "lifetime": {
            "identity": identity(),
            "capture_sha256": stdout_digest,
            "start_us": BASE + 90_000,
            "end_us": BASE + 120_000,
            "coverage": "corroborated",
            "registered_us": BASE + 91_000,
            "before_us": BASE + 95_000,
            "after_us": BASE + 111_000,
        },
        "clock": {
            "start_sample": start,
            "end_sample": end,
        },
        "workload": {
            "expected_nonce": NONCE,
            "prepared_nonce": NONCE,
            "released_nonce": NONCE,
            "expected_sha256": hashlib.sha256(b"payload").hexdigest(),
            "released_sha256": hashlib.sha256(b"payload").hexdigest(),
            "byte_count": 7,
            "release_count": 1,
            "release_sample": release,
            "terminal_sample": terminal,
            "result_gate_before": "held",
            "result_gate_after": "held",
            "expected_readiness_path": PATH,
        },
        "access": {
            "registered": access(),
            "before": access(),
            "after": access(),
        },
    }
    return value


def install_rows(document, raws, records):
    raw = b"".join(raws)
    document["capture"]["raw_stdout"] = raw
    document["rows"] = records
    document["lifetime"]["capture_sha256"] = hashlib.sha256(raw).hexdigest()


def configure_window(document, start, release, terminal, end):
    samples = [
        clock_sample(start, 1_000_000),
        clock_sample(release, 1_000_000 + release - start),
        clock_sample(terminal, 1_000_000 + terminal - start),
        clock_sample(end, 1_000_000 + end - start),
    ]
    document["clock"] = {"start_sample": samples[0], "end_sample": samples[3]}
    document["workload"]["release_sample"] = samples[1]
    document["workload"]["terminal_sample"] = samples[2]
    life = document["lifetime"]
    life.update(start_us=BASE + start, registered_us=BASE + start + 1_000,
                before_us=BASE + start + 2_000, after_us=BASE + terminal + 1_000,
                end_us=BASE + end)


CALIBRATION = (
    b"22:46:55.376406  write             F=3    B=0x10"
    b"                                                                                                                                                                              0.000045   Python.2602912\n"
    b"22:46:55.376410  write             F=4  [  9]"
    b"                                                                                                                                                                                 0.000001   Python.2602912\n"
    b"22:46:55.376449  write             F=1    B=0x8"
    b"                                                                                                                                                                               0.000002   Python.2602912\n"
)


def calibration_rows():
    lines = CALIBRATION.splitlines(keepends=True)
    fds = (3, 4, 1)
    errors = (None, 9, None)
    rows = []
    for index, (raw, fd, error) in enumerate(zip(lines, fds, errors)):
        rows.append(decoded(raw, index, "write", "write", fd=fd, errno=error))
    return rows


class D16FaultTraceProducerTests(unittest.TestCase):
    def refused(self, result, reason):
        self.assertEqual(set(result), {"verdict", "reason", "oracle", "write_row_indexes"})
        self.assertEqual((result["verdict"], result["reason"]), ("refused", reason))
        self.assertIsNone(result["oracle"])
        self.assertEqual(result["write_row_indexes"], [])

    def test_archived_calibration_projects_every_write_byte_and_source_index(self):
        projected, indexes = fault_trace_projection.project_writes(CALIBRATION, calibration_rows())
        self.assertEqual(projected, CALIBRATION)
        self.assertEqual(indexes, [0, 1, 2])

    def test_projection_refuses_metadata_mismatch_and_hidden_write_rows(self):
        rows = calibration_rows()
        rows[1]["op"] = "read"
        with self.assertRaises(ValueError):
            fault_trace_projection.project_writes(CALIBRATION, rows)

        hidden = calibration_rows()
        hidden[0]["kind"] = "other"
        hidden[0]["fd"] = None
        hidden[0]["errno"] = None
        with self.assertRaises(ValueError):
            fault_trace_projection.project_writes(CALIBRATION, hidden)

    def test_projection_refuses_unsupported_write_family_even_when_labelled_other(self):
        raw = other_row(10, "pwritev", "F=3 B=0x10")
        record = decoded(raw, 0, "other", "pwritev")
        with self.assertRaises(ValueError):
            fault_trace_projection.project_writes(raw, [record])

    def test_full_synthetic_trace_delegates_literal_errno_28_to_unchanged_oracle(self):
        document = full_document()
        fault = write_row(106_500, result="[  28]")
        install_rows(document, [document["capture"]["raw_stdout"], fault],
                     document["rows"] + [decoded(fault, 2, "write", "write", fd=3, errno=28)])
        result = fault_trace_producer.evaluate(document)
        self.assertEqual(result["verdict"], "pass")
        self.assertEqual(result["reason"], "target_write_enospc")
        self.assertEqual(result["oracle"]["errno"], 28)
        self.assertEqual(result["write_row_indexes"], [1, 2])

    def test_full_evaluation_refuses_missing_readiness_and_priority_is_closed(self):
        document = full_document()
        row = write_row(106_000)
        install_rows(document, [row], [decoded(row, 0, "write", "write", fd=3)])
        result = fault_trace_producer.evaluate(document)
        self.refused(result, "producer_readiness")

        document = full_document()
        document["capture"]["truncated"] = True
        document["rows"] = []
        document["registered"] = {}
        self.refused(fault_trace_producer.evaluate(document), "producer_capture")

    def test_lifetime_refuses_same_inode_close_reopen_and_target_sync(self):
        document = full_document()
        close = other_row(96_000, "close", "F=3")
        reopen = other_row(97_000, "open", "F=3")
        records = [
            decoded(close, 0, "fd_lifecycle", "close", fd=3, errno=0),
            decoded(reopen, 1, "fd_lifecycle", "open", fd=3, errno=0),
        ]
        original_rows = document["capture"]["raw_stdout"].splitlines(keepends=True)
        records.extend(document["rows"])
        records[2:] = [
            decoded(original_rows[0], 2, "readiness", "open", fd=9, path=PATH, errno=0),
            decoded(original_rows[1], 3, "write", "write", fd=3),
        ]
        install_rows(document, [close, reopen, *original_rows], records)
        self.refused(fault_trace_producer.evaluate(document), "producer_lifetime")

        document = full_document()
        sync = other_row(96_000, "fsync", "F=3")
        ready, output = document["capture"]["raw_stdout"].splitlines(keepends=True)
        install_rows(document, [sync, ready, output], [
            decoded(sync, 0, "fd_lifecycle", "fsync", fd=3, errno=0),
            decoded(ready, 1, "readiness", "open", fd=9, path=PATH, errno=0),
            decoded(output, 2, "write", "write", fd=3),
        ])
        self.refused(fault_trace_producer.evaluate(document), "producer_lifetime")

    def test_access_mode_must_corroborate_supplied_writable_identity(self):
        document = full_document()
        document["before"]["writable"] = False
        document["lifetime"]["identity"]["writable"] = False
        self.refused(fault_trace_producer.evaluate(document), "producer_identity")

        document = full_document()
        document["access"]["before"]["mode"] = "r"
        self.refused(fault_trace_producer.evaluate(document), "producer_access")

    def test_descriptor_family_error_on_another_fd_still_refuses_lifetime(self):
        for op in ("dup2", "fcntl"):
            with self.subTest(op=op):
                document = full_document()
                raw_operation = other_row(96_000, op, "F=9 [  9]")
                ready, output = document["capture"]["raw_stdout"].splitlines(keepends=True)
                install_rows(document, [raw_operation, ready, output], [
                    decoded(raw_operation, 0, "target_nonwrite_error", op, fd=9, errno=9),
                    decoded(ready, 1, "readiness", "open", fd=9, path=PATH, errno=0),
                    decoded(output, 2, "write", "write", fd=3),
                ])
                self.refused(fault_trace_producer.evaluate(document), "producer_lifetime")

    def test_row_outside_corroborated_capture_interval_refuses_clock(self):
        document = full_document()
        earlier = other_row(80_000, "read", "F=8")
        ready, output = document["capture"]["raw_stdout"].splitlines(keepends=True)
        install_rows(document, [earlier, ready, output], [
            decoded(earlier, 0, "other", "read"),
            decoded(ready, 1, "readiness", "open", fd=9, path=PATH, errno=0),
            decoded(output, 2, "write", "write", fd=3),
        ])
        self.refused(fault_trace_producer.evaluate(document), "producer_clock")

    def test_identity_failure_precedes_invalid_access_mode(self):
        document = full_document()
        document["rows"][0]["pid"] = PID + 1
        document["access"]["before"]["mode"] = "r"
        self.refused(fault_trace_producer.evaluate(document), "producer_identity")

    def test_projection_rejects_raw_control_suffix_and_control_path(self):
        controlled = other_row(10, "read", "F=8 \x01")
        with self.assertRaises(ValueError):
            fault_trace_projection.project_writes(
                controlled, [decoded(controlled, 0, "other", "read")]
            )

        raw = other_row(10, "open", "F=9")
        record = decoded(
            raw, 0, "readiness", "open", fd=9, path="/private/tmp/x\x01", errno=0,
        )
        with self.assertRaises(ValueError):
            fault_trace_projection.project_writes(raw, [record])

    def test_failed_open_refuses_lifetime(self):
        document = full_document()
        failed_open = other_row(96_000, "open", "F=-1 errno=2")
        ready, output = document["capture"]["raw_stdout"].splitlines(keepends=True)
        install_rows(document, [failed_open, ready, output], [
            decoded(failed_open, 0, "fd_lifecycle", "open", errno=2),
            decoded(ready, 1, "readiness", "open", fd=9, path=PATH, errno=0),
            decoded(output, 2, "write", "write", fd=3),
        ])
        self.refused(fault_trace_producer.evaluate(document), "producer_lifetime")

    def test_workload_clock_and_lifetime_failures_have_distinct_reasons(self):
        cases = []
        document = full_document()
        document["workload"]["released_nonce"] = "b" * 32
        cases.append((document, "producer_workload"))
        document = full_document()
        document["workload"]["release_count"] = 2
        cases.append((document, "producer_workload"))
        document = full_document()
        document["workload"]["release_sample"]["utc_offset_minutes"] = 60
        cases.append((document, "producer_clock"))
        document = full_document()
        document["workload"]["terminal_sample"]["monotonic_us"] += 2_000
        cases.append((document, "producer_clock"))
        document = full_document()
        document["lifetime"]["coverage"] = "unknown"
        cases.append((document, "producer_lifetime"))
        for document, reason in cases:
            with self.subTest(reason=reason):
                self.refused(fault_trace_producer.evaluate(document), reason)

        document = full_document()
        raw_error = other_row(106_000, "fsync", "F=3 [  5]")
        ready = document["capture"]["raw_stdout"].splitlines(keepends=True)[0]
        install_rows(document, [ready, raw_error], [
            decoded(ready, 0, "readiness", "open", fd=9, path=PATH, errno=0),
            decoded(raw_error, 1, "target_nonwrite_error", "fsync", fd=3, errno=5),
        ])
        result = fault_trace_producer.evaluate(document)
        self.assertEqual((result["verdict"], result["reason"]), ("refused", "nonwrite_target_error"))
        document = full_document()
        result = fault_trace_producer.evaluate(document)
        self.assertEqual((result["verdict"], result["reason"]), ("unexercised", "target_success_only"))
        document = full_document()
        wrong_fd = write_row(106_000, fd=4, result="[  9]")
        ready = document["capture"]["raw_stdout"].splitlines(keepends=True)[0]
        install_rows(document, [ready, wrong_fd], [
            decoded(ready, 0, "readiness", "open", fd=9, path=PATH, errno=0),
            decoded(wrong_fd, 1, "write", "write", fd=4, errno=9),
        ])
        result = fault_trace_producer.evaluate(document)
        self.assertEqual((result["verdict"], result["reason"]), ("unexercised", "no_target_write"))

    def test_genuine_calibration_in_synthetic_window_still_lacks_readiness(self):
        document = full_document()
        configure_window(document, 370_000, 378_000, 380_000, 390_000)
        install_rows(document, CALIBRATION.splitlines(keepends=True), calibration_rows())
        self.refused(fault_trace_producer.evaluate(document), "producer_readiness")


if __name__ == "__main__":
    unittest.main()
