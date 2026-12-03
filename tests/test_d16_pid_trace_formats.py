"""Source candidate printer forms remain explicitly qualified as such."""

import unittest

from d16_runtime.pid_trace_decode import decode_row


class FormatProfileTests(unittest.TestCase):
    def test_literal_source_candidate_open_and_reopen_examples(self):
        opened = decode_row(
            "12:00:00.000001 open F=7 (R_______F__X___) /tmp/ready 0.000001 helper.123", 0)
        reopened = decode_row(
            "12:00:00.000002 open F=8 (RW______F__X___) /tmp/target 0.000001 helper.123", 1)
        self.assertEqual(opened["open_mode"], "R_______F__X___")
        self.assertEqual(reopened["open_mode"], "RW______F__X___")
        self.assertEqual(opened["format_basis"], "source_candidate")
        self.assertEqual(reopened["format_basis"], "source_candidate")

    def test_flag_positions_length_access_and_trailing_fields_refuse(self):
        base = "12:00:00.000001 open F=7 ({}) /tmp/ready 0.000001 helper.123"
        invalid_modes = (
            "R_______F__X__", "RW_______F__X___", "R_______Z__X___",
            "_W_______F__X___", "R_______F__X__X",
        )
        for mode in invalid_modes:
            with self.subTest(mode=mode):
                self.assertTrue(decode_row(base.format(mode), 0)["malformed"])
        self.assertTrue(decode_row(base.format("R_______F__X___") + " extra", 0)["malformed"])
        self.assertTrue(decode_row(
            "12:00:00.000001 open F=7 (R_______F__X___) errno=2 0.000001 helper.123", 0
        )["malformed"])

    def test_archived_synthetic_open_remains_distinct_from_source_candidate(self):
        row = decode_row("12:00:00.000001 open F=7 /tmp/ready 0.000001 helper.123", 0)
        self.assertFalse(row["malformed"])
        self.assertEqual(row["format_basis"], "archived_synthetic")
        self.assertIsNone(row["open_mode"])

    def test_source_candidate_physical_printer_form_keeps_block_and_device(self):
        row = decode_row(
            "12:00:00.000001 WrData[ANT2UP] D=0x00000012 B=0x1000 "
            "/dev/disk3 /tmp/unrelated 0.000001 helper.123", 0)
        self.assertFalse(row["malformed"])
        self.assertEqual(row["format_basis"], "source_candidate")
        self.assertEqual(row["device"], "/dev/disk3")
        self.assertEqual(row["disk_block"], 0x12)
        self.assertEqual(row["observed_b"], 0x1000)

    def test_malformed_physical_flags_errors_and_trailing_fields_refuse(self):
        suffix = "D=0x00000012 B=0x1000 /dev/disk3 0.000001 helper.123"
        invalid = (
            "WrData[] " + suffix,
            "WrData[ANT0U] " + suffix,
            "WrData[ANT2UP] errno=13 " + suffix,
            "WrData[ANT2UP] " + suffix + " extra",
            "PAGE_IN " + suffix,
        )
        for body in invalid:
            with self.subTest(body=body):
                row = decode_row("12:00:00.000001 " + body, 0)
                self.assertTrue(row["malformed"])


if __name__ == "__main__":
    unittest.main()
