"""Metadata command admission and original-child bounds, using injected fakes."""

import unittest

from d16_runtime.pid_trace_host import Refusal
from test_d16_pid_trace_transport import Harness


class MetadataTests(unittest.TestCase):
    def test_unpinned_argv_and_oversized_stdin_refuse_before_spawn(self):
        harness = Harness()
        transport = harness.transport()
        with self.assertRaises(Refusal):
            transport.metadata(("/usr/bin/other",), 1.0)
        with self.assertRaises(Refusal):
            transport.metadata(("stat", "--case"), 1.0, input_data=b"x" * 65)
        self.assertEqual(harness.children, [])

    def test_hard_command_count_cap_refuses_without_child_growth(self):
        harness = Harness()
        transport = harness.transport()
        transport.metadata_serial = 256
        with self.assertRaises(Refusal):
            transport.metadata(("stat", "--case"), 1.0)
        self.assertEqual(harness.children, [])

    def test_timeout_refusal_keeps_original_metadata_owner(self):
        harness = Harness()
        transport = harness.transport()
        with self.assertRaises(Refusal):
            transport.metadata(("stat", "--case"), 0.02)
        owner = transport.metadata_role
        self.assertEqual(owner, "metadata_1")
        self.assertIs(transport.registry[owner]["process"], harness.children[0])
        with self.assertRaises(Refusal):
            transport.metadata(("stat", "--case"), 0.04)
        self.assertEqual(len(harness.children), 1)


if __name__ == "__main__":
    unittest.main()
