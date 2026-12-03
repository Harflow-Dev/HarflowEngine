"""Conservative trace decoding and calibration-only classification regressions."""

import unittest

from d16_runtime.pid_trace_decode import decode_row
from d16_runtime.pid_trace_evidence import categorize_row, classify_rows
from d16_runtime.pid_trace_binding import case_paths
from d16_runtime.pid_trace_calibration import Calibration
from test_d16_pid_trace_calibration import (
    BOOT, LEASE, MARKER, TARGET, TRACE_PID, FakeTransport, identity, row,
)


def workload(transport):
    transport.workload_epoch = transport.time.wall() + 1
    return [line.rstrip() for line in transport.workload_rows().decode().splitlines()]


def marker_row(epoch):
    return row(epoch, "open", f"F=8 {MARKER}").rstrip()


class EvidenceTests(unittest.TestCase):
    def test_dotted_labels_and_blocked_write_suffix_are_decoded_strictly(self):
        ordinary = row(1_765_000_010.0, "write", "F=3 B=0xc").rstrip()
        blocked = ordinary.replace("Python.12345", "worker.task.12345").replace(
            "0.000001 worker", "0.000001 W worker")
        self.assertEqual(decode_row(ordinary, 0)["observed_b"], 12)
        decoded = decode_row(blocked, 1)
        self.assertFalse(decoded["malformed"])
        self.assertEqual(decoded["observed_b"], 12)
        self.assertTrue(decode_row(blocked + " extra", 2)["malformed"])

    def test_duplicate_workload_discriminator_refuses(self):
        transport = FakeTransport()
        rows = [marker_row(1_765_000_010.0), *workload(transport)]
        for index in range(1, len(rows)):
            with self.subTest(discriminator=index):
                duplicated = rows + [rows[index]]
                result = classify_rows(duplicated, dict(A=3, B=4, C=5, L=6), TARGET, MARKER,
                                       go_wall=transport.workload_epoch,
                                       end_wall=transport.workload_epoch + 1,
                                       ready_index=0)
                self.assertEqual(result["feasibility"]["status"], "fail")

    def test_repeated_marker_polling_uses_only_selected_ready_row(self):
        transport = FakeTransport()
        marker = marker_row(1_765_000_010.0)
        rows = [marker, marker, *workload(transport)]
        result = classify_rows(rows, dict(A=3, B=4, C=5, L=6), TARGET, MARKER,
                               go_wall=transport.workload_epoch,
                               end_wall=transport.workload_epoch + 1,
                               ready_index=0)
        self.assertEqual(result["feasibility"]["status"], "pass")
        self.assertEqual(result["operations"]["ready"]["rows"], [0])

    def test_malformed_potential_case_write_remains_ambiguous(self):
        row_text = "12:00:00.000010 write F=3 B=0xc unexpected 0.000001 Python.12345"
        decoded = categorize_row(row_text, 0, dict(A=3, B=4, C=5, L=6), TARGET, MARKER)
        self.assertTrue(decoded["malformed"])
        self.assertEqual(decoded["fd"], 3)
        self.assertEqual(decoded["category"], "ambiguous")

    def test_pipe_endpoint_reads_and_writes_precede_readiness(self):
        transport = FakeTransport()
        calibration = Calibration(transport, clock=transport.time.monotonic,
                                  wall=transport.time.wall)
        calibration.paths = case_paths(TARGET, MARKER, LEASE)
        calibration.prepare(MARKER)
        epoch = transport.time.wall()
        transport.events.insert(0, dict(stream="trace_stdout", data=(
            row(epoch, "read", "F=0 B=0x4")
            + row(epoch + 0.000001, "write", "F=1 B=0xc")).encode()))
        calibration.release(MARKER)
        self.assertIn(b"go\n", transport.commands)

    def test_marker_batch_with_later_target_mutation_refuses_before_go(self):
        transport = FakeTransport()
        calibration = Calibration(transport, clock=transport.time.monotonic,
                                  wall=transport.time.wall)
        calibration.paths = case_paths(TARGET, MARKER, LEASE)
        calibration.prepare(MARKER)
        marker = row(transport.marker_epoch, "open", f"F=8 {MARKER}")
        write = row(transport.marker_epoch + 0.000001, "write", "F=3 B=0xc")
        transport.events = [dict(stream="trace_stdout", data=(marker + write).encode())]
        with self.assertRaises(ValueError):
            calibration.release(MARKER)
        self.assertNotIn(b"go\n", transport.commands)

    def test_reported_duplicate_fd_is_scoped_only_after_dupfd_row(self):
        transport = FakeTransport()
        transport.workload_epoch = transport.time.wall() + 1
        fds = dict(A=3, B=4, C=5, L=6, D=7)
        marker = marker_row(transport.workload_epoch - 0.5)
        before_duplicate = row(transport.workload_epoch - 0.001, "close", "F=7").rstrip()
        rows = [marker, before_duplicate, *workload(transport)]
        base = classify_rows(rows, fds, TARGET, MARKER,
                             go_wall=transport.workload_epoch,
                             end_wall=transport.workload_epoch + 1,
                             ready_index=0)
        self.assertEqual(base["feasibility"]["status"], "pass")

        after_duplicate = rows + [row(transport.workload_epoch + 0.01,
                                      "close", "F=7").rstrip()]
        result = classify_rows(after_duplicate, fds, TARGET, MARKER,
                               go_wall=transport.workload_epoch,
                               end_wall=transport.workload_epoch + 1,
                               ready_index=0)
        self.assertEqual(result["feasibility"]["status"], "fail")

    def test_unknown_uppercase_filesystem_operation_is_not_noise(self):
        row_text = "12:00:00.000010 IOCTL F=99 <SOMETHING> 0.000001 Python.12345"
        classified = categorize_row(row_text, 0, dict(A=3, B=4, C=5, L=6), TARGET, MARKER)
        self.assertIn(classified["category"], ("unqualified", "ambiguous"))
        self.assertIsNone(classified["operation"])

    def test_case_workload_rows_at_window_boundaries_refuse(self):
        transport = FakeTransport()
        rows = [marker_row(1_765_000_010.0), *workload(transport)]
        start = transport.workload_epoch
        end = start + 1
        rows.append(row(end, "close", "F=3").rstrip())
        result = classify_rows(rows, dict(A=3, B=4, C=5, L=6), TARGET, MARKER,
                               go_wall=start, end_wall=end, ready_index=0)
        self.assertEqual(result["feasibility"]["status"], "fail")
        self.assertIn(len(rows) - 1, result["outside_window_rows"])


if __name__ == "__main__":
    unittest.main()
