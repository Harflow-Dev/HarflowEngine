"""Mock-only writer-candidate selection and helper-settlement tests."""
import time
import unittest
from unittest import mock

from d16_runtime.policy import CustodyError, Identity
from d16_runtime.registration import writer_candidate


CTL = "/release/harflow-ctl"
OWNER = 100
PEER = 101


def process_row(pid, parent, group, command):
    return f"{pid} {parent} {group} {command}\n"


def command_result(output):
    command = mock.Mock()
    command.wait.return_value = (0, output.encode(), b"")
    return command


def sample(pid, parent, path):
    return {
        "identity": Identity(pid, 10, 20, "12345678-1234-4234-8234-123456789abc"),
        "ppid": parent,
        "pgid": OWNER,
        "session": OWNER,
        "zombie": False,
        "path": path,
    }


class WriterCandidateTests(unittest.TestCase):
    def test_unexpected_owner_child_is_a_registration_refusal(self):
        rows = (process_row(OWNER, 1, OWNER, CTL)
                + process_row(PEER, OWNER, OWNER, "/fake/claude")
                + process_row(202, OWNER, OWNER, "/unexpected/helper"))
        factory = mock.Mock(side_effect=[command_result(rows)])
        observer = mock.Mock()
        observer.sample.return_value = sample(202, OWNER, "/unexpected/helper")
        with self.assertRaisesRegex(CustodyError, "unexplained owner child or group member"):
            writer_candidate(observer, {"identity": Identity(
                OWNER, 10, 20, "12345678-1234-4234-8234-123456789abc")},
                PEER, CTL, time.monotonic() + 5, factory)

    def test_unexpected_owner_group_member_is_a_registration_refusal(self):
        rows = (process_row(OWNER, 1, OWNER, CTL)
                + process_row(PEER, OWNER, OWNER, "/fake/claude")
                + process_row(203, 7, OWNER, "/unexpected/worker"))
        factory = mock.Mock(side_effect=[command_result(rows)])
        observer = mock.Mock()
        observer.sample.return_value = sample(203, 7, "/unexpected/worker")
        with self.assertRaisesRegex(CustodyError, "unexplained owner child or group member"):
            writer_candidate(observer, {"identity": Identity(
                OWNER, 10, 20, "12345678-1234-4234-8234-123456789abc")},
                PEER, CTL, time.monotonic() + 5, factory)

    def test_transient_ps_child_must_disappear_before_writer_is_accepted(self):
        first = (process_row(OWNER, 1, OWNER, CTL)
                 + process_row(PEER, OWNER, OWNER, "/fake/claude")
                 + process_row(204, OWNER, OWNER, "/bin/ps"))
        second = (process_row(OWNER, 1, OWNER, CTL)
                  + process_row(PEER, OWNER, OWNER, "/fake/claude")
                  + process_row(205, OWNER, OWNER, CTL))
        factory = mock.Mock(side_effect=[
            command_result(first), command_result(second),
            command_result(f"{CTL} __task-writer\n"),
        ])
        writer = sample(205, OWNER, CTL)
        observer = mock.Mock()
        observer.sample.return_value = writer
        owner = {"identity": Identity(
            OWNER, 10, 20, "12345678-1234-4234-8234-123456789abc")}
        with mock.patch("d16_runtime.registration.time.sleep") as sleep:
            self.assertEqual(writer_candidate(observer, owner, PEER, CTL,
                                              time.monotonic() + 5, factory), writer)
        self.assertEqual(factory.call_count, 3)
        sleep.assert_called_once_with(.05)


if __name__ == "__main__":
    unittest.main()
