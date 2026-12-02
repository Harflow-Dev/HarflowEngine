"""Pure regressions for the D16 calibrated stdout trace oracle."""

import unittest

from d16_runtime import fault_trace


PID = 64385
BOOT = "34b11da5-8cfc-4f92-a0c0-ae2720af621a"
ARGV = ["/usr/bin/sudo", "-n", "/usr/bin/fs_usage", "-w", "-f", "filesys",
        "-t", "5", str(PID)]
BASE_US = (22 * 3600 + 46 * 60 + 55) * 1_000_000 + 376_400

# Literal rows captured by the approved fs_usage calibration. In particular,
# the failed EBADF write has no B= field, which is part of the observed format.
CALIBRATED_SUCCESS = (
    b"22:46:55.376406  write             F=3    B=0x10"
    b"                                                                                                                                                                              0.000045   Python.2602912\n"
)
CALIBRATED_EBADF = (
    b"22:46:55.376410  write             F=4  [  9]"
    b"                                                                                                                                                                                 0.000001   Python.2602912\n"
)


def bookend(fd=3, *, path="/private/tmp/d16-witness/stdout.raw", inode=709792833):
    return {
        "pid": PID,
        "uid": 503,
        "boot": BOOT,
        "start_seconds": 1764715614,
        "start_microseconds": 123456,
        "executable": "/usr/bin/python3",
        "fd": fd,
        "writable": True,
        "path": path,
        "device": 16777233,
        "inode": inode,
    }


def row(timestamp, syscall="write", fd=3, suffix="B=0x10", *, thread=2602912):
    return f"{timestamp}  {syscall:<17} F={fd:<4} {suffix:<8} 0.000001   Python.{thread}\n".encode("ascii")


def document(trace=b"", **changes):
    value = {
        "argv": ARGV.copy(),
        "write_stdout": trace,
        "stderr": b"",
        "exit_code": 0,
        "integrity_verified": True,
        "clock_verified": True,
        "fd_lifetime_verified": True,
        "nonempty_workload_verified": True,
        "nonwrite_target_error": False,
        "readiness_us": BASE_US - 2_000_000,
        "start_us": BASE_US,
        "end_us": BASE_US + 10_000,
        "registered": bookend(),
        "before": bookend(),
        "after": bookend(),
    }
    value.update(changes)
    return value


class D16FaultTraceTests(unittest.TestCase):
    def assert_result(self, result, verdict, reason, *, target_rows=None):
        self.assertEqual(set(result), {
            "verdict", "reason", "matched_index", "matched_line", "errno", "target_rows"
        })
        self.assertEqual((result["verdict"], result["reason"]), (verdict, reason))
        if verdict == "refused":
            self.assertIsNone(result["matched_index"])
            self.assertIsNone(result["matched_line"])
            self.assertIsNone(result["errno"])
            self.assertEqual(result["target_rows"], [])
        if target_rows is not None:
            self.assertEqual(result["target_rows"], target_rows)
        return result

    def test_literal_calibration_rows_are_parsed_without_inventing_byte_counts(self):
        success = self.assert_result(
            fault_trace.evaluate(document(CALIBRATED_SUCCESS)),
            "unexercised", "target_success_only",
        )
        self.assertEqual(success["target_rows"][0]["observed_b"], 16)
        self.assertIsNone(success["target_rows"][0]["errno"])
        self.assertEqual(success["target_rows"][0]["line"], CALIBRATED_SUCCESS[:-1].decode("ascii"))

        ebadf = self.assert_result(
            fault_trace.evaluate(document(
                CALIBRATED_EBADF,
                registered=bookend(fd=4), before=bookend(fd=4), after=bookend(fd=4),
            )), "refused", "target_other_errno"
        )
        self.assertIsNone(ebadf["matched_line"])

    def test_partial_success_then_errno_28_passes_with_original_projection_index(self):
        before = row("22:46:55.376401", fd=7)
        success = row("22:46:55.376406", suffix="B=0x10")
        fault = row("22:46:55.376410", suffix="[  28]")
        result = fault_trace.evaluate(document(before + success + fault))
        self.assertEqual((result["verdict"], result["reason"]), ("pass", "target_write_enospc"))
        self.assertEqual((result["matched_index"], result["errno"]), (2, 28))
        self.assertEqual(result["matched_line"], fault[:-1].decode("ascii"))
        self.assertEqual([item["index"] for item in result["target_rows"]], [1, 2])
        self.assertEqual(set(result["target_rows"][0]), {
            "index", "timestamp_us", "syscall", "fd", "observed_b", "errno", "line"
        })
        self.assertEqual(result["target_rows"][0]["observed_b"], 16)

    def test_source_format_tight_errno_bracket_matches_high_target_fd(self):
        trace = (
            b"22:46:55.376406  write             F=123[ 28]"
            b"                                                                                                                                                                                 0.000001   Python.2602912\n"
        )
        bound = bookend(fd=123)
        result = fault_trace.evaluate(document(
            trace, registered=bound, before=bound.copy(), after=bound.copy(),
        ))
        self.assertEqual((result["verdict"], result["reason"]), ("pass", "target_write_enospc"))
        self.assertEqual((result["target_rows"][0]["fd"], result["errno"]), (123, 28))

    def test_wrong_fd_is_not_target_evidence_and_success_only_is_unexercised(self):
        wrong_fd = row("22:46:55.376406", fd=9, suffix="[ 28]")
        result = fault_trace.evaluate(document(wrong_fd))
        self.assert_result(result, "unexercised", "no_target_write", target_rows=[])

    def test_target_rows_before_window_are_retained_only_by_source_not_scored(self):
        early = row("22:46:55.376399")
        result = fault_trace.evaluate(document(early))
        self.assert_result(result, "unexercised", "no_target_write", target_rows=[])

    def test_target_after_window_and_both_gate_boundaries_refuse(self):
        cases = (
            (row("22:46:55.386410", suffix="[ 28]"), "target_after_window"),
            (row("22:46:55.376400", suffix="[ 28]"), "gate_boundary"),
            (row("22:46:55.386400", suffix="[ 28]"), "gate_boundary"),
        )
        for trace, reason in cases:
            with self.subTest(reason=reason):
                self.assert_result(fault_trace.evaluate(document(trace)), "refused", reason)
        fault = row("22:46:55.376406", suffix="[ 28]")
        outside = row("22:46:55.386410", suffix="[ 28]")
        self.assert_result(fault_trace.evaluate(document(fault + outside)), "refused", "target_after_window")

    def test_any_target_row_after_enospc_refuses_even_if_fault_was_found(self):
        fault = row("22:46:55.376406", suffix="[ 28]")
        later = row("22:46:55.376410")
        self.assert_result(fault_trace.evaluate(document(fault + later)), "refused", "target_after_enospc")

    def test_second_enospc_row_refuses_single_fault_witness(self):
        first = row("22:46:55.376406", suffix="[ 28]")
        second = row("22:46:55.376410", suffix="[ 28]")
        self.assert_result(fault_trace.evaluate(document(first + second)), "refused", "target_after_enospc")

    def test_other_target_errno_and_nonwrite_target_error_have_distinct_reasons(self):
        ebadf = row("22:46:55.376406", suffix="[  9]")
        self.assert_result(fault_trace.evaluate(document(ebadf)), "refused", "target_other_errno")
        self.assert_result(
            fault_trace.evaluate(document(ebadf, nonwrite_target_error=True)),
            "refused", "nonwrite_target_error",
        )

    def test_closed_row_grammar_rejects_loss_headers_blanks_and_malformed_bytes(self):
        invalid = (
            b"fs_usage header\n",
            b"\n",
            b"22:46:55.376406  fcntl             F=3  [ 28] 0.000001 Python.2602912\n",
            row("22:46:55.376406")[:-1],  # incomplete record framing
            b"22:46:55.376406  write             F=3 B=0x10\xff\n",
            row("22:46:55.376406") + b"dropped events\n",
        )
        for trace in invalid:
            with self.subTest(trace=trace[:60]):
                self.assert_result(fault_trace.evaluate(document(trace)), "refused", "invalid_trace")

    def test_trace_order_is_strict_and_duplicate_timestamps_refuse(self):
        later = row("22:46:55.376410")
        earlier = row("22:46:55.376406", suffix="[ 28]")
        duplicate = row("22:46:55.376406", suffix="[ 28]")
        for trace in (later + earlier, duplicate + duplicate):
            with self.subTest(trace=trace):
                self.assert_result(fault_trace.evaluate(document(trace)), "refused", "row_order")

    def test_identity_requires_exact_registered_pid_uid_boot_executable_and_fd_binding(self):
        cases = (
            ("registered PID", {"registered": {**bookend(), "pid": PID + 1}}, "identity"),
            ("UID", {"before": {**bookend(), "uid": 502}}, "identity"),
            ("boot", {"after": {**bookend(), "boot": BOOT.upper()}}, "identity"),
            ("fd", {"after": bookend(fd=4)}, "identity"),
            ("path", {"after": bookend(path="/private/tmp/other.raw")}, "identity"),
            ("inode", {"after": bookend(inode=709792834)}, "identity"),
            ("writable", {"after": {**bookend(), "writable": False}}, "identity"),
        )
        for label, overrides, reason in cases:
            with self.subTest(label=label):
                self.assert_result(fault_trace.evaluate(document(**overrides)), "refused", reason)

    def test_exact_argv_and_closed_document_and_bookend_schemas_are_required(self):
        cases = (
            ({"extra": 1}, "invalid_input"),
            ({"argv": ARGV[:-1]}, "invalid_input"),
            ({"argv": ARGV[:-1] + [str(PID + 1)]}, "identity"),
            ({"registered": {**bookend(), "extra": "surprise"}}, "identity"),
            ({"before": {key: val for key, val in bookend().items() if key != "inode"}}, "identity"),
            ({"start_us": True}, "invalid_input"),
            ({"write_stdout": "not bytes"}, "invalid_input"),
        )
        for overrides, reason in cases:
            with self.subTest(overrides=overrides):
                self.assert_result(fault_trace.evaluate(document(**overrides)), "refused", reason)

    def test_producer_attestations_and_clock_readiness_gate_passage(self):
        for field, value, reason in (
            ("integrity_verified", False, "integrity"),
            ("fd_lifetime_verified", False, "integrity"),
            ("clock_verified", False, "clock_or_readiness"),
            ("readiness_us", BASE_US, "clock_or_readiness"),
            ("readiness_us", BASE_US - 6_000_000, "clock_or_readiness"),
            ("nonempty_workload_verified", False, "integrity"),
        ):
            with self.subTest(field=field, value=value):
                self.assert_result(fault_trace.evaluate(document(**{field: value})), "refused", reason)

    def test_nonzero_exit_stderr_and_record_caps_refuse(self):
        fault = row("22:46:55.376406", suffix="[ 28]")
        cases = (
            (document(fault, exit_code=1), "trace_error"),
            (document(fault, stderr=b"warning\n"), "trace_error"),
            (document(fault * 129), "invalid_trace"),
            (document(
                b"22:46:55.376406" + b" " * 500
                + b"write F=3 B=0x10 0.000001 Python.2602912\n"
            ), "invalid_trace"),
            (document(b"x" * 65537), "invalid_input"),
        )
        for value, reason in cases:
            with self.subTest(reason=reason, size=len(value["write_stdout"])):
                self.assert_result(fault_trace.evaluate(value), "refused", reason)


if __name__ == "__main__":
    unittest.main()
