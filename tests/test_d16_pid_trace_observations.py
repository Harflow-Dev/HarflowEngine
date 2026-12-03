"""Strict metadata parsers reject ambiguous or incomplete host observations."""

import unittest
from types import SimpleNamespace
from unittest.mock import patch

from d16_runtime.pid_trace_host import Refusal
from d16_runtime.pid_trace_observations import inventory, parse_census, parse_lsof


class ObservationTests(unittest.TestCase):
    def test_lsof_requires_complete_exact_fd_inventory(self):
        valid = b"p456\nf3\nau\nD0x1000001\ni709\nn/private/tmp/case/target\n"
        self.assertEqual(set(parse_lsof(valid, 456, (3,))[3]),
                         {"fd", "access", "device", "inode", "path"})
        for raw in (valid.replace(b"p456", b"p457"),
                    valid.replace(b"D0x1000001", b"D0xnope"),
                    valid + b"\nf4\nau\nD0x1\ni710\nn/private/tmp/other\n",
                    valid.replace(b"au", b"au\nar"),
                    valid.replace(b"n/private/tmp/case/target", b"nrelative")):
            with self.subTest(raw=raw), self.assertRaises(Refusal):
                parse_lsof(raw, 456, (3,))

    def test_census_preserves_labels_and_numeric_delimiters_only(self):
        rows = parse_census(
            b"1\t0  0 /sbin/launchd\n456 1 503  relative worker label  \n"
            b"457 1 503 /usr/bin/python3\n")
        self.assertEqual(rows, [
            dict(pid=1, ppid=0, uid=0, comm="/sbin/launchd"),
            dict(pid=456, ppid=1, uid=503, comm=" relative worker label  "),
            dict(pid=457, ppid=1, uid=503, comm="/usr/bin/python3"),
        ])

    def test_census_refuses_malformed_and_unbounded_records(self):
        for raw in (b"456 1 503\n", b"456 1 503   \n",
                    b"456 1 503 relative\n456 1 503 second\n",
                    b"x 1 503 /usr/bin/python3\n", b"456 1 503 /bad\x00label\n",
                    b"456 1 503 /bad\x7flabel\n", b"\xff", b"", b"1 0 0 /sbin/launchd",
                    b"1 0 0 /" + b"x" * 262145 + b"\n"):
            with self.subTest(raw=raw), self.assertRaises(Refusal):
                parse_census(raw)

    def test_census_refuses_decimal_fields_too_long_for_integer_conversion(self):
        raw = b"1 0 " + b"9" * 5000 + b" /worker\n"
        with self.assertRaisesRegex(Refusal, "census_fields"):
            parse_census(raw)

    def test_inventory_final_component_is_nofollow_and_directory_fd_is_closed(self):
        case = "/private/tmp/case"
        paths = {"target": case + "/target", "lease": case + "/lease"}
        root = SimpleNamespace(st_dev=9, st_ino=20)
        regular = SimpleNamespace(st_mode=0o100600, st_dev=9, st_ino=21)
        calls = []

        def open_case(path, flags):
            calls.append(("open", path, flags))
            return 88

        def stat_path(path, **kwargs):
            calls.append(("stat", path, kwargs))
            return root if path == case else regular

        def close_case(fd):
            calls.append(("close", fd))

        with patch("d16_runtime.pid_trace_observations.os.path.realpath", return_value=case):
            result = inventory(case, paths, opener=open_case, closer=close_case,
                               statter=stat_path, fstat=lambda _fd: root)
        self.assertEqual(result["lease"]["inode"], 21)
        self.assertEqual(calls[1][2], dict(dir_fd=88, follow_symlinks=False))
        self.assertEqual(calls[-1], ("close", 88))


if __name__ == "__main__":
    unittest.main()
