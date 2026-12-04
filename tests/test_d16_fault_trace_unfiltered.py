"""Offline regressions for the independent R2 unfiltered trace adapter."""

import hashlib
import unittest

from d16_runtime import fault_trace_unfiltered as adapter


PID = 4242
TOOL_SHA256 = "d13fc7a0b33d90cc6b7d6b2fcc544a296d7fe54da2ef98269169d7cb5f333f8d"
ARGV = ["/usr/bin/sudo", "-n", "/usr/bin/fs_usage", "-w", "-t", "5", str(PID)]


def row(op, body, *, us=1, actor="helper.123", duration="0.000001", wait=False):
    tail = f"{duration}{' W' if wait else ''}   {actor}"
    return f"12:00:00.{us:06}  {op:<17} {body} {tail}\n".encode("ascii")


def project(*rows, argv=None, pid=PID, digest=TOOL_SHA256):
    return adapter.project(b"".join(rows), argv=ARGV if argv is None else argv,
                          expected_pid=pid, tool_sha256=digest)


class UnfilteredTraceTests(unittest.TestCase):
    def rejected(self, raw, reason, **kwargs):
        with self.assertRaisesRegex(ValueError, f"^{reason}$"):
            project(raw, **kwargs)

    def test_projects_every_supported_syscall_and_preserves_display_fields(self):
        lines = [
            row("open", "F=3 (RW______F__X___) /private/tmp/out", us=1, wait=True),
            row("close", "F=3", us=2),
            row("read", "F=3 B=0x10", us=3),
            row("select", "S=1", us=4),
            row("write", "F=3 B=0x10", us=5),
            row("fcntl", "F=3 <FULLFSYNC>", us=6),
            row("fcntl", "F=3 <SETLK>", us=7),
            row("fcntl", "F=3 <DUPFD>", us=8),
            row("dup2", "F=5 F=4", us=9),
        ]
        value = project(*lines)
        self.assertEqual(value["profile"], "r2-unfiltered-format-v1")
        self.assertEqual(value["selector_pid"], PID)
        self.assertEqual(value["capture_sha256"], hashlib.sha256(b"".join(lines)).hexdigest())
        self.assertEqual(len(value["rows"]), len(lines))
        self.assertEqual(value["write_stdout"], lines[4])
        self.assertEqual(value["write_row_indexes"], [4])
        self.assertEqual(value["rows"][0]["fields"], {
            "returned_fd": 3, "mode": "RW______F__X___", "path": "/private/tmp/out"})
        self.assertEqual(value["rows"][0]["displayed_wait"], True)
        self.assertEqual(value["rows"][1]["fields"], {"fd": 3})
        self.assertEqual(value["rows"][2]["fields"], {"fd": 3, "returned_bytes": 16})
        self.assertEqual(value["rows"][3]["fields"], {"ready_count": 1})
        self.assertEqual(value["rows"][5]["fields"], {"fd": 3, "command": "FULLFSYNC"})
        self.assertEqual(value["rows"][8]["fields"], {"old_fd": 5, "returned_fd": 4})
        for index, source in enumerate(lines):
            item = value["rows"][index]
            self.assertEqual(item["index"], index)
            self.assertEqual(item["sha256"], hashlib.sha256(source).hexdigest())
            self.assertEqual(item["raw"], source)
            self.assertEqual(item["timestamp_us"], 43_200_000_000 + index + 1)
            self.assertEqual(item["displayed_actor"], "helper.123")
            self.assertEqual(item["duration"], "0.000001")

    def test_physical_completion_is_retained_even_for_same_target_and_never_projected(self):
        syscall = row("write", "F=4 B=0x20", us=1)
        physical = row("WrData[S]", "D=0x00000012 B=0x1000 /dev/disk3 /private/tmp/target", us=2)
        value = project(syscall, physical)
        self.assertEqual(value["write_stdout"], syscall)
        self.assertEqual(value["write_row_indexes"], [0])
        observed = value["rows"][1]
        self.assertEqual(observed["kind"], "physical_completion")
        self.assertEqual(observed["fields"], {
            "device": "/dev/disk3", "block": 0x12, "completed_bytes": 0x1000,
            "vnode_path": "/private/tmp/target"})
        self.assertNotIn("fd", observed["fields"])
        self.assertNotIn("errno", observed["fields"])

    def test_physical_only_capture_has_empty_write_projection(self):
        physical = row("WrData[S]", "D=0x00000012 B=0x1000 /dev/disk3 /private/tmp/target")
        value = project(physical)
        self.assertEqual(value["write_stdout"], b"")
        self.assertEqual(value["write_row_indexes"], [])
        self.assertEqual(len(value["rows"]), 1)
        self.assertEqual(value["rows"][0]["kind"], "physical_completion")

    def test_errno_is_only_a_literal_row_operand_without_verdict(self):
        ebadf = row("write", "F=4 [  9]", us=1)
        enospc = row("write", "F=4 [ 28]", us=2)
        value = project(ebadf, enospc)
        self.assertEqual(value["write_stdout"], ebadf + enospc)
        self.assertEqual(value["write_row_indexes"], [0, 1])
        self.assertEqual(value["rows"][0]["fields"], {"fd": 4, "returned_bytes": None, "errno": 9})
        self.assertEqual(value["rows"][1]["fields"], {"fd": 4, "returned_bytes": None, "errno": 28})
        self.assertNotIn("verdict", value)
        self.assertNotIn("authenticated", value)

    def test_zero_writes_and_tied_timestamps_preserve_original_order(self):
        first = row("close", "F=7", us=8, actor="first.1", wait=False)
        second = row("select", "S=0", us=8, actor="second.2", wait=True)
        value = project(first, second)
        self.assertEqual(value["write_stdout"], b"")
        self.assertEqual(value["write_row_indexes"], [])
        self.assertEqual([item["index"] for item in value["rows"]], [0, 1])
        self.assertEqual([item["displayed_actor"] for item in value["rows"]], ["first.1", "second.2"])
        self.assertEqual([item["displayed_wait"] for item in value["rows"]], [False, True])

    def test_profile_pin_and_exact_builtin_input_types_are_required(self):
        sample = row("close", "F=3")
        wrong_argv = ARGV.copy()
        wrong_argv.insert(4, "-f")
        wrong_argv.insert(5, "filesys")
        for kwargs in (
            {"argv": wrong_argv},
            {"argv": ARGV[:-1] + [str(PID + 1)]},
            {"digest": "A" * 64},
            {"digest": TOOL_SHA256[:-1]},
            {"pid": True},
            {"pid": 0},
            {"pid": 1 << 31},
            {"argv": tuple(ARGV)},
        ):
            with self.subTest(kwargs=kwargs):
                self.rejected(sample, "profile", **kwargs)
        with self.assertRaises((ValueError, TypeError)):
            adapter.project(bytearray(sample), argv=ARGV, expected_pid=PID, tool_sha256=TOOL_SHA256)

    def test_malformed_aliases_unknown_rows_and_incomplete_capture_refuse_whole_input(self):
        invalid_rows = (
            row("fcntl", "F=3 <F_FULLFSYNC>"),
            row("dup2", "F=5 T=4"),
            row("open", "F=3 /private/tmp/x"),
            row("write_nocancel", "F=3 B=0x10"),
            row("pwrite", "F=3 B=0x10"),
            row("WrData[S]", "D=0x00000012 B=0x1000 /dev/disk3"),
            row("RdData[S]", "D=0x00000012 B=0x1000 /dev/disk3 /private/tmp/x"),
            row("WrData[A]", "D=0x00000012 B=0x1000 /dev/disk3 /private/tmp/x"),
            row("WrData[SN]", "D=0x00000012 B=0x1000 /dev/disk3 /private/tmp/x"),
            row("open", "F=3 (_W______F__X___) /private/tmp/x"),
            row("open", "F=3 (R_______F__X___) /private/tmp/../x"),
            row("WrData[S]", "D=0x00000012 B=0x1000 /dev/disk3 /private/tmp/../x"),
            row("close", "F=3 extra"),
        )
        for source in invalid_rows:
            with self.subTest(source=source):
                self.rejected(source, "row_format")
        self.rejected(row("close", "F=3")[:-1], "capture")
        self.rejected(row("close", "F=3") + b"\xff\n", "capture")
        with self.assertRaisesRegex(ValueError, "^capture$"):
            adapter.project(bytearray(row("close", "F=3")), argv=ARGV,
                            expected_pid=PID, tool_sha256=TOOL_SHA256)

    def test_bounds_and_backward_clock_refuse(self):
        self.rejected(row("close", "F=3", us=2) + row("close", "F=4", us=1), "row_order")
        self.rejected(b"x" * 262145, "capture")
        self.rejected(row("close", "F=3") * 961, "capture")
        self.rejected(row("close", "F=3") + b"x" * 1024 + b"\n", "capture")

    def test_projection_byte_limit_refuses_many_individually_valid_rows(self):
        # First establish this padded spelling is a valid representative write row.
        one = (b"12:00:00.000001  write             F=4 B=0x1 "
               + b" " * 700 + b"0.000001   helper.123\n")
        self.assertEqual(project(one)["write_stdout"], one)
        many = []
        for index in range(100):
            many.append((f"12:00:00.{index + 1:06}  write             F=4 B=0x1 ".encode()
                         + b" " * 700 + b"0.000001   helper.123\n"))
        self.assertGreater(sum(map(len, many)), 65536)
        self.rejected(b"".join(many), "projection_bounds")


if __name__ == "__main__":
    unittest.main()
