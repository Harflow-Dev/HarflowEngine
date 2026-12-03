"""Closed-schema, bounds, timing, and attribution cases for the D16 verifier."""

import copy
import hashlib
import unittest

from d16_runtime import fault_trace_producer, fault_trace_projection
from test_d16_fault_trace_producer import (
    BASE, CALIBRATION, PATH, PID, access, clock_sample, decoded, full_document,
    calibration_rows, identity, install_rows, other_row, write_row, configure_window,
)


class D16FaultTraceProducerBoundsTests(unittest.TestCase):
    def refused(self, document, reason):
        result = fault_trace_producer.evaluate(document)
        self.assertEqual((result["verdict"], result["reason"]), ("refused", reason))
        self.assertIsNone(result["oracle"])
        self.assertEqual(result["write_row_indexes"], [])

    def test_calibration_bytes_have_stable_digest(self):
        self.assertEqual(
            hashlib.sha256(CALIBRATION).hexdigest(),
            "52894ec006f77f0d857b570de1bb906251705918c0f6e33d0a6b27100cfeed42",
        )

    def test_capture_wait_and_loss_indicators_refuse(self):
        changes = (
            ("exit_code", 1), ("stderr", b"warning"), ("timed_out", True),
            ("drop_count", 1), ("collector_status", "incomplete"),
        )
        for field, value in changes:
            with self.subTest(field=field):
                document = full_document()
                document["capture"][field] = value
                self.refused(document, "producer_capture")

    def test_capture_schema_and_aggregate_bounds_refuse_as_input(self):
        for operation in (
            lambda d: d["capture"].pop("stderr"),
            lambda d: d["capture"].update(extra=True),
            lambda d: d["capture"].update(raw_stdout=b"x" * 262_145),
            lambda d: d["capture"].update(exit_code=True),
        ):
            document = full_document()
            operation(document)
            self.refused(document, "producer_input")

    def test_projection_requires_nonempty_complete_bounded_rows(self):
        for raw in (b"", b"x" * 262_145, b"22:46:55.000001  read F=8", b"x\n"):
            with self.subTest(length=len(raw)):
                with self.assertRaises(ValueError):
                    fault_trace_projection.project_writes(raw, [])

        long_row = other_row(1, "read", "F=8")[:-1] + b" " * 1020 + b"\n"
        record = decoded(long_row, 0, "other", "read")
        with self.assertRaises(ValueError):
            fault_trace_projection.project_writes(long_row, [record])

        rows, records = [], []
        for index in range(1025):
            raw = other_row(index + 1, "read", "F=8")
            rows.append(raw)
            records.append(decoded(raw, index, "other", "read"))
        with self.assertRaises(ValueError):
            fault_trace_projection.project_writes(b"".join(rows), records)

    def test_projection_rejects_missing_extra_duplicate_digest_and_index(self):
        lines = CALIBRATION.splitlines(keepends=True)
        valid = calibration_rows()
        broken = copy.deepcopy(valid)
        broken[0]["sha256"] = "0" * 64
        cases = [
            (CALIBRATION, valid[:-1]),
            (CALIBRATION + lines[0], valid),
            (CALIBRATION, valid + [dict(valid[0], index=3)]),
            (lines[0] + lines[0], [valid[0], dict(valid[0], index=1)]),
            (CALIBRATION, broken),
            (CALIBRATION, [dict(valid[0], index=1), *valid[1:]]),
        ]
        for raw, records in cases:
            with self.subTest(rows=len(records), bytes=len(raw)), self.assertRaises(ValueError):
                fault_trace_projection.project_writes(raw, records)

    def test_unsupported_write_family_and_malformed_write_grammar_refuse(self):
        for op in ("writev", "writev_nocancel", "pwrite", "pwritev", "aio_write", "lio_listio"):
            raw = other_row(1, op, "F=3 B=0x10")
            with self.subTest(op=op), self.assertRaises(ValueError):
                fault_trace_projection.project_writes(raw, [decoded(raw, 0, "other", op)])
        raw = other_row(1, "write", "FD=3 B=0x10")
        record = decoded(raw, 0, "write", "write", fd=3)
        with self.assertRaises(ValueError):
            fault_trace_projection.project_writes(raw, [record])

    def test_capture_lifetime_workload_access_row_and_clock_schemas_are_closed(self):
        cases = []
        document = full_document()
        document["rows"][0].pop("path")
        cases.append((document, "producer_projection"))
        document = full_document()
        document["rows"][0]["extra"] = True
        cases.append((document, "producer_projection"))
        document = full_document()
        document["lifetime"].pop("coverage")
        cases.append((document, "producer_lifetime"))
        document = full_document()
        document["lifetime"]["extra"] = True
        cases.append((document, "producer_lifetime"))
        document = full_document()
        document["workload"].pop("byte_count")
        cases.append((document, "producer_workload"))
        document = full_document()
        document["workload"]["extra"] = True
        cases.append((document, "producer_workload"))
        document = full_document()
        document["access"]["before"]["extra"] = True
        cases.append((document, "producer_access"))
        document = full_document()
        document["access"].pop("after")
        cases.append((document, "producer_access"))
        document = full_document()
        document["workload"]["release_sample"]["extra"] = True
        cases.append((document, "producer_clock"))
        document = full_document()
        document["clock"].pop("end_sample")
        cases.append((document, "producer_clock"))
        document = full_document()
        document["clock"]["start_sample"]["monotonic_us"] = True
        cases.append((document, "producer_clock"))
        document = full_document()
        document["lifetime"]["after_us"] = True
        cases.append((document, "producer_lifetime"))
        document = full_document()
        document["workload"]["release_count"] = True
        cases.append((document, "producer_workload"))
        document = full_document()
        document["access"]["registered"]["pid"] = True
        cases.append((document, "producer_access"))
        document = full_document()
        document["rows"][0]["index"] = True
        cases.append((document, "producer_projection"))
        for document, reason in cases:
            with self.subTest(reason=reason):
                self.refused(document, reason)

    def test_capture_identity_digest_and_lifetime_ordering_are_bound(self):
        document = full_document()
        document["capture"]["argv"][-1] = str(PID + 1)
        self.refused(document, "producer_identity")

        document = full_document()
        document["before"]["inode"] += 1
        self.refused(document, "producer_identity")

        for mutate in (
            lambda d: d["lifetime"].update(capture_sha256="0" * 64),
            lambda d: d["lifetime"].update(identity=identity(fd=4)),
            lambda d: d["lifetime"].update(after_us=BASE + 100_000),
        ):
            document = full_document()
            mutate(document)
            self.refused(document, "producer_lifetime")

    def test_readiness_identity_timing_and_count_are_checked(self):
        cases = []
        document = full_document()
        document["rows"][0]["path"] = PATH + "/wrong"
        cases.append((document, "producer_readiness"))
        document = full_document()
        document["rows"][0]["fd"] = document["registered"]["fd"]
        cases.append((document, "producer_readiness"))
        document = full_document()
        ready = other_row(102_500, "open", "F=9")
        output = document["capture"]["raw_stdout"].splitlines(keepends=True)[1]
        install_rows(document, [ready, output], [
            decoded(ready, 0, "readiness", "open", fd=9, path=PATH, errno=0),
            decoded(output, 1, "write", "write", fd=3),
        ])
        cases.append((document, "producer_readiness"))
        document = full_document()
        ready = other_row(90_500, "open", "F=9")
        output = document["capture"]["raw_stdout"].splitlines(keepends=True)[1]
        install_rows(document, [ready, output], [
            decoded(ready, 0, "readiness", "open", fd=9, path=PATH, errno=0),
            decoded(output, 1, "write", "write", fd=3),
        ])
        cases.append((document, "producer_readiness"))
        document = full_document()
        ready = other_row(99_500, "open", "F=9")
        old_ready, output = document["capture"]["raw_stdout"].splitlines(keepends=True)
        second = decoded(ready, 1, "readiness", "open", fd=10, path=PATH, errno=0)
        install_rows(document, [old_ready, ready, output], [
            decoded(old_ready, 0, "readiness", "open", fd=9, path=PATH, errno=0),
            second,
            decoded(output, 2, "write", "write", fd=3),
        ])
        cases.append((document, "producer_readiness"))
        document = full_document()
        configure_window(document, 90_000, 6_000_000, 6_010_000, 6_100_000)
        cases.append((document, "producer_readiness"))
        document = full_document()
        document["rows"][0]["pid"] = PID + 1
        cases.append((document, "producer_identity"))
        for document, reason in cases:
            with self.subTest(reason=reason):
                self.refused(document, reason)

    def test_clock_rejects_day_change_edge_rows_and_accumulated_drift(self):
        document = full_document()
        day = 86_400_000_000
        deltas = (day - 15_000 - BASE, day - 5_000 - BASE,
                  day - 1_000 - BASE, day + 10_000 - BASE)
        ready = other_row(day - 7_000 - BASE, "open", "F=9")
        output = write_row(day - 3_000 - BASE)
        install_rows(document, [ready, output], [
            decoded(ready, 0, "readiness", "open", fd=9, path=PATH, errno=0),
            decoded(output, 1, "write", "write", fd=3),
        ])
        samples = [clock_sample(delta, 1_000_000 + delta - deltas[0])
                   for delta in deltas]
        document["clock"] = {"start_sample": samples[0], "end_sample": samples[3]}
        document["workload"]["release_sample"], document["workload"]["terminal_sample"] = samples[1:3]
        document["lifetime"].update(
            start_us=day - 15_000, registered_us=day - 14_000,
            before_us=day - 13_000, after_us=day, end_us=day + 10_000,
        )
        self.refused(document, "producer_clock")
        document = full_document()
        boundary = write_row(102_000)
        ready = document["capture"]["raw_stdout"].splitlines(keepends=True)[0]
        install_rows(document, [ready, boundary], [
            decoded(ready, 0, "readiness", "open", fd=9, path=PATH, errno=0),
            decoded(boundary, 1, "write", "write", fd=3),
        ])
        self.refused(document, "producer_clock")
        document = full_document()
        samples = [
            document["clock"]["start_sample"],
            document["workload"]["release_sample"],
            document["workload"]["terminal_sample"],
            document["clock"]["end_sample"],
        ]
        for index, sample in enumerate(samples[1:], 1):
            sample["wall_epoch_us"] += index * 800
        self.refused(document, "producer_clock")
        for nonce in ("0" * 32, "A" * 32):
            document = full_document()
            document["workload"].update(
                expected_nonce=nonce, prepared_nonce=nonce, released_nonce=nonce,
            )
            self.refused(document, "producer_workload")

    def test_f4_archived_ebadf_is_scored_with_synthetic_writable_fd4(self):
        document = full_document()
        lines = CALIBRATION.splitlines(keepends=True)
        ready = other_row(370_000, "open", "F=9")
        wrong_fd = lines[1]
        configure_window(document, 368_000, 374_000, 380_000, 390_000)
        for key in ("registered", "before", "after"):
            document[key] = identity(fd=4)
        document["lifetime"]["identity"] = identity(fd=4)
        document["access"] = {key: access(fd=4) for key in ("registered", "before", "after")}
        install_rows(document, [ready, wrong_fd], [
            decoded(ready, 0, "readiness", "open", fd=9, path=PATH, errno=0),
            decoded(wrong_fd, 1, "write", "write", fd=4, errno=9),
        ])
        result = fault_trace_producer.evaluate(document)
        self.assertEqual((result["verdict"], result["reason"]), ("refused", "target_other_errno"))

        document["access"]["before"]["mode"] = "r"
        self.refused(document, "producer_access")
        document["access"]["before"] = access(fd=4)
        del document["access"]["after"]
        self.refused(document, "producer_access")

    def test_lifecycle_descriptor_path_must_be_null(self):
        for op in ("close", "dup", "dup2", "dup3", "fcntl", "fsync", "fdatasync"):
            raw = other_row(1, op, "F=3")
            record = decoded(raw, 0, "fd_lifecycle", op, fd=3, errno=0, path="/private/tmp/x")
            with self.subTest(op=op), self.assertRaises(ValueError):
                fault_trace_projection.project_writes(raw, [record])

    def test_non_target_open_path_preserves_target_success_only_verdict(self):
        document = full_document()
        opened = other_row(98_000, "open", "F=8")
        ready, output = document["capture"]["raw_stdout"].splitlines(keepends=True)
        install_rows(document, [opened, ready, output], [
            decoded(opened, 0, "fd_lifecycle", "open", fd=8,
                    path="/private/tmp/d16-witness/cache", errno=0),
            decoded(ready, 1, "readiness", "open", fd=9, path=PATH, errno=0),
            decoded(output, 2, "write", "write", fd=3),
        ])
        result = fault_trace_producer.evaluate(document)
        self.assertEqual((result["verdict"], result["reason"]), ("unexercised", "target_success_only"))


if __name__ == "__main__":
    unittest.main()
