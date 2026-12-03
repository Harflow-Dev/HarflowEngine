"""Strict source-candidate decoding and inert helper control setup tests."""

import errno
import unittest
from unittest.mock import patch

from d16_runtime import pid_trace_helper
from d16_runtime.pid_trace_decode import decode_row
from d16_runtime.pid_trace_evidence import classify_rows, readiness_rows


def select_row(body, suffix="0.000001 helper.123"):
    return f"12:00:00.000001 select {body} {suffix}"


class SelectFormatTests(unittest.TestCase):
    def test_exact_zero_and_one_are_source_candidates_without_authority(self):
        for count in ("0", "1"):
            with self.subTest(count=count):
                row = decode_row(select_row(f"S={count}"), 4)
                self.assertFalse(row["malformed"])
                self.assertEqual(row["select_count"], int(count))
                self.assertEqual(row["format_basis"], "source_candidate")
                self.assertEqual(row["errno"], 0)
                for key in ("fd", "path", "source", "target"):
                    self.assertIsNone(row[key])

        dotted = decode_row(select_row("S=1", "0.000001 helper.task.123"), 5)
        self.assertFalse(dotted["malformed"])
        self.assertEqual(dotted["select_count"], 1)

    def test_near_miss_select_forms_remain_unqualified(self):
        invalid = (
            select_row("S=0", "0.000001 helper.123",).replace(" select ", " select_nocancel "),
            select_row("S=2"), select_row("S=01"), select_row("S=-1"),
            select_row("S=0", "[1] 0.000001 helper.123"),
            select_row("S=0 F=3"), select_row("S=0 /tmp/path"),
            select_row("S=0", "0.000001 helper.123 extra"),
            select_row("S=0", "0.000001 helper.bad.notpid"),
        )
        for text in invalid:
            with self.subTest(text=text):
                self.assertTrue(decode_row(text, 0)["malformed"])

    def test_select_is_ancillary_in_readiness_and_scorer(self):
        text = select_row("S=1")
        rows = readiness_rows([text], {}, "/target", "/marker")
        self.assertEqual(rows, [])

        scored = classify_rows([text], {}, "/target", "/marker")
        self.assertEqual(scored["decoded"][0]["select_count"], 1)
        self.assertEqual(scored["decoded"][0]["format_basis"], "source_candidate")
        self.assertEqual(scored["operations"], {
            name: {"status": "absent", "rows": []}
            for name in scored["operations"]
        })
        self.assertEqual(scored["feasibility"]["status"], "fail")

    def test_select_before_known_marker_does_not_hide_readiness(self):
        rows = [
            select_row("S=1"),
            "12:00:00.000002 open F=9 /marker 0.000001 helper.123",
        ]
        ready = readiness_rows(rows, {}, "/target", "/marker")
        self.assertEqual([row["index"] for row in ready], [1])
        self.assertEqual(ready[0]["category"], "marker")

    def test_native_padded_select_printer_is_a_source_candidate(self):
        row = decode_row(
            "12:00:00.000003  select                   S=1   0.000001 helper.123",
            2,
        )
        self.assertFalse(row["malformed"])
        self.assertEqual(row["select_count"], 1)
        self.assertEqual(row["format_basis"], "source_candidate")

    def test_errno_only_select_remains_unqualified(self):
        row = decode_row(
            "12:00:00.000004  select                 [  4] 0.000001 helper.123",
            3,
        )
        self.assertTrue(row["malformed"])
        self.assertIsNone(row["select_count"])
        self.assertEqual(row["format_reason"], "unqualified_trace_format")


class HelperControlSetupTests(unittest.TestCase):
    def test_stdout_is_nonblocking_once_before_open_and_prepared_report(self):
        events = []
        next_fd = iter((10, 11, 12, 13, 14))

        def set_blocking(fd, value):
            events.append(("set_blocking", fd, value))

        def open_file(path, flags, *args):
            events.append(("open", path))
            return next(next_fd)

        def write(fd, data):
            events.append(("write", fd, data))
            return len(data)

        with patch.object(pid_trace_helper.os, "set_blocking", side_effect=set_blocking), \
             patch.object(pid_trace_helper.os, "open", side_effect=open_file), \
             patch.object(pid_trace_helper.os, "close"), \
             patch.object(pid_trace_helper.os, "write", side_effect=write), \
             patch.object(pid_trace_helper.os, "getpid", return_value=99), \
             patch.object(pid_trace_helper, "_command", return_value=None):
            pid_trace_helper.cooperate("/scratch", clock=lambda: 1.0)

        self.assertEqual(events[0], ("set_blocking", 1, False))
        self.assertEqual([e[0] for e in events].count("set_blocking"), 1)
        first_open = next(i for i, event in enumerate(events) if event[0] == "open")
        prepared_write = next(i for i, event in enumerate(events)
                              if event[0] == "write" and b'"probe":"prepared"' in event[2])
        self.assertLess(0, first_open)
        self.assertGreater(prepared_write, first_open)

    def test_blocked_initial_setup_fails_before_any_open(self):
        with patch.object(pid_trace_helper.os, "set_blocking",
                          side_effect=BlockingIOError(errno.EAGAIN, "blocked")), \
             patch.object(pid_trace_helper.os, "open") as open_file:
            with self.assertRaises(BlockingIOError):
                pid_trace_helper.cooperate("/scratch", clock=lambda: 1.0)
        open_file.assert_not_called()

    def test_blocked_or_partial_report_write_fails(self):
        record = {"probe": "prepared"}
        with patch.object(pid_trace_helper.os, "write",
                          side_effect=BlockingIOError(errno.EAGAIN, "blocked")):
            with self.assertRaises(BlockingIOError):
                pid_trace_helper._report(record.copy(), 5.0, lambda: 1.0)
        with patch.object(pid_trace_helper.os, "write", return_value=1):
            with self.assertRaisesRegex(RuntimeError, "partial report"):
                pid_trace_helper._report(record.copy(), 5.0, lambda: 1.0)


if __name__ == "__main__":
    unittest.main()
