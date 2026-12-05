"""Synthetic regressions for held-writer installed-format row adoption."""
from datetime import datetime, timedelta, timezone
import unittest

from d16_runtime.held_writer_checkpoint import CustodyError
from d16_runtime.held_writer_trace_row import (
    ClockPoint, HeldInputs, OriginalCapture, adopt,
)
from test_d16_held_writer_checkpoint import fixture as checkpoint_fixture


ROOT = "/scratch/case/state"
MARKER = ROOT + "/store.identity"
BOOT = "d0000000-0000-4000-8000-000000000000"
TRACE_SHA = "a" * 64


def row(seconds, operation, body):
    return (f"12:00:{seconds:09.6f} {operation} {body} "
            "0.000001 harflow-ctl.701")


def open_row(seconds=3, fd=7, path=MARKER, mode=None):
    flags = f" ({mode})" if mode is not None else ""
    return row(seconds, "open", f"F={fd}{flags} {path}")


def physical_row(seconds=5):
    return row(seconds, "WrData[S]", "D=0x00000001 B=0x200 /dev/disk1 /scratch/case/state")


def fixture(lines=None):
    pinned, capture = checkpoint_fixture()
    pre = capture(1_000_000_000, 2_000_000_000, 11)
    post = capture(6_000_000_000, 7_000_000_000, 12)
    local = datetime(2026, 12, 5, 12, 0, 0, tzinfo=timezone(timedelta(hours=7)))
    wall_us = int(local.timestamp() * 1_000_000)
    before = ClockPoint(1_000_000, wall_us, 1_000_001, "2026-12-05", 7 * 3600)
    after = ClockPoint(11_000_000, wall_us + 10_000_000, 11_000_001,
                       "2026-12-05", 7 * 3600)
    inputs = HeldInputs(
        pinned, pre, post, 1_000_000_000, 3_000_000_000,
        8_000_000_000, 9_000_000_000, before, after, 456, TRACE_SHA,
    )
    stdout = ("\n".join(lines or [open_row()]) + "\n").encode("ascii")
    capture = OriginalCapture(
        stdout, b"", 900, ("/usr/bin/sudo", "-n", "/usr/bin/fs_usage", "-w", "-t", "5", "701"),
        (900, 0), 0, 5_500_000_000, 5_000_000_000, 5_000_000_001,
        (
            {"pid": 900, "ppid": 456, "uid": 0, "boot": BOOT,
             "birth": "sudo-birth", "alive": True, "path": "/usr/bin/sudo"},
            {"pid": 901, "ppid": 900, "uid": 0, "boot": BOOT,
             "birth": "trace-birth", "alive": True, "path": "/usr/bin/fs_usage"},
        ), TRACE_SHA, None, False,
    )
    return capture, inputs


class HeldWriterTraceRowTests(unittest.TestCase):
    def test_selects_first_of_multiple_exact_opens_and_retains_all_raw_rows(self):
        lines = [
            open_row(2, 8, ROOT + "/other"),
            open_row(3, 7, mode="R_______F__X___"),
            physical_row(),
            open_row(6, 9),
        ]
        capture, inputs = fixture(lines)
        proof = adopt(capture, inputs)
        self.assertEqual(proof.index, 1)
        self.assertEqual(proof.raw_row, lines[1].encode("ascii") + b"\n")
        self.assertEqual(proof.rows, tuple(lines))
        self.assertEqual(proof.stdout, capture.stdout)
        self.assertEqual(proof.stderr, b"")
        self.assertEqual(proof.monotonic_range_us, (3_999_000, 4_001_001))

    def test_open_without_flags_is_accepted_and_no_flags_are_inferred(self):
        capture, inputs = fixture([open_row()])
        proof = adopt(capture, inputs)
        self.assertEqual(proof.index, 0)
        self.assertEqual(proof.rows[0], open_row())

    def test_refuses_uncertain_prefix_and_unapproved_open_forms(self):
        for lines in (
            ["not a decoded row", open_row()],
            [row(3, "open", "F=bad /scratch/elsewhere") , open_row()],
            [row(3, "openat", "F=8 /scratch/case/state/store.identity"), open_row()],
            [row(3, "open_nocancel", "F=8 /scratch/case/state/store.identity"), open_row()],
            [row(2, "open", "F=8 /store.identity"), open_row()],
        ):
            with self.subTest(lines=lines):
                capture, inputs = fixture(lines)
                with self.assertRaises(CustodyError):
                    adopt(capture, inputs)

    def test_unrelated_alternative_open_is_ruled_out_but_diagnostic_after_match_refuses(self):
        lines = [row(2, "open_nocancel", "F=8 /scratch/other"), open_row(),
                 row(4, "future_operation", "opaque")]
        capture, inputs = fixture(lines)
        proof = adopt(capture, inputs)
        self.assertEqual(proof.index, 1)
        self.assertEqual(proof.rows, tuple(lines))
        capture, inputs = fixture([open_row(), "diagnostic without a trace clock"])
        with self.assertRaises(CustodyError):
            adopt(capture, inputs)
        capture, inputs = fixture([
            row(2, "open_nocancel", f"F=8 {MARKER}"), open_row(4, fd=9),
        ])
        with self.assertRaises(CustodyError):
            adopt(capture, inputs)

    def test_wrong_path_or_registered_stdout_fd_does_not_match(self):
        for line in (open_row(3, 5), open_row(3, 6, ROOT + "/other")):
            capture, inputs = fixture([line])
            with self.subTest(line=line), self.assertRaises(CustodyError):
                adopt(capture, inputs)

    def test_registered_fd_is_skipped_and_next_independent_fd_is_selected(self):
        lines = [open_row(2, 5), row(2, "fstat64", "F=8"),
                 row(2, "future_operation", "opaque"),
                 open_row(2, 9, ROOT + "/unrelated.identity"), open_row(3, 9)]
        capture, inputs = fixture(lines)
        proof = adopt(capture, inputs)
        self.assertEqual(proof.index, 4)
        self.assertEqual(proof.rows, tuple(lines))

    def test_partial_overlap_before_later_eligible_row_refuses_in_stream_order(self):
        later = open_row(2.5, 9)
        capture, inputs = fixture([later])
        object.__setattr__(capture, "stdout_eof_ns", 4_000_000_000)
        self.assertEqual(adopt(capture, inputs).index, 0)
        capture, inputs = fixture([open_row(3, 8), later])
        object.__setattr__(capture, "stdout_eof_ns", 4_000_000_000)
        with self.assertRaisesRegex(CustodyError, "candidate timing uncertainty"):
            adopt(capture, inputs)

    def test_refuses_clock_date_offset_drift_order_and_held_boundaries(self):
        mutations = (
            lambda i: object.__setattr__(i, "clock_after", ClockPoint(
                11_000_000, i.clock_after.wall_us, 11_000_001, "2026-12-06", 7 * 3600)),
            lambda i: object.__setattr__(i, "clock_after", ClockPoint(
                11_000_000, i.clock_after.wall_us, 11_000_001, "2026-12-05", 8 * 3600)),
            lambda i: object.__setattr__(i, "clock_after", ClockPoint(
                11_000_000, i.clock_after.wall_us + 10_000, 11_000_001,
                "2026-12-05", 7 * 3600)),
            lambda i: object.__setattr__(i, "clock_after", ClockPoint(
                900_000, i.clock_after.wall_us, 900_001, "2026-12-05", 7 * 3600)),
            lambda i: object.__setattr__(i, "guard_close_start_ns", 4_999_000_000),
            lambda i: object.__setattr__(i, "ready_ns", 5_100_000_000),
        )
        for mutate in mutations:
            capture, inputs = fixture()
            mutate(inputs)
            with self.subTest(mutate=mutate), self.assertRaises(CustodyError):
                adopt(capture, inputs)

    def test_refuses_missing_raw_stdout_or_original_eof(self):
        for field, value in (("stdout", None), ("stdout_eof_ns", 0),
                             ("stderr_eof_ns", 0), ("raw_wait", (900, None))):
            capture, inputs = fixture()
            object.__setattr__(capture, field, value)
            with self.subTest(field=field), self.assertRaises(CustodyError):
                adopt(capture, inputs)

    def test_refuses_role_argv_and_marker_bookend_mismatches(self):
        capture, inputs = fixture()
        object.__setattr__(capture, "argv", capture.argv[:-1] + ("702",))
        cases = [(capture, inputs)]
        capture, inputs = fixture()
        object.__setattr__(capture, "raw_wait", (900, 1))
        cases.append((capture, inputs))
        capture, inputs = fixture()
        capture.chain[1]["path"] = "/usr/bin/other"
        cases.append((capture, inputs))
        capture, inputs = fixture()
        inputs.pre_capture["marker_after"]["inode"] += 1
        cases.append((capture, inputs))
        for capture, inputs in cases:
            with self.assertRaises(CustodyError):
                adopt(capture, inputs)

    def test_requires_no_collector_loss_and_journal_integrity(self):
        for field, value in (("loss", "raw_sink_failed"), ("journal_failed", True)):
            capture, inputs = fixture()
            object.__setattr__(capture, field, value)
            with self.subTest(field=field), self.assertRaises(CustodyError):
                adopt(capture, inputs)

    def test_candidate_must_be_wholly_inside_held_interval_and_stdout_eof(self):
        capture, inputs = fixture([open_row(8)])
        with self.assertRaises(CustodyError):
            adopt(capture, inputs)
        capture, inputs = fixture()
        object.__setattr__(capture, "stdout_eof_ns", 3_999_000_000)
        with self.assertRaises(CustodyError):
            adopt(capture, inputs)
        capture, inputs = fixture()
        object.__setattr__(capture, "stderr_eof_ns", 3_500_000_000)
        self.assertEqual(adopt(capture, inputs).index, 0)


if __name__ == "__main__":
    unittest.main()
