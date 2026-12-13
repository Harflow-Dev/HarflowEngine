"""Mounted-host refusal and ACL inspection behavior."""
import unittest
from unittest import mock

from d16_runtime import mounted_host
from d16_runtime.policy import CustodyError

import d16_owner


def setUpModule():
    d16_owner.use_current_owner()


class MountedHostTests(unittest.TestCase):
    def test_acl_check_requires_one_clean_permission_line(self):
        host = mock.Mock()
        host.run.return_value = {"stdout": b"drwx------  2 user staff 64 Dec  2 12:00 payload\n"}
        mounted_host.acl_clean(host, "/case/payload")
        host.run.assert_called_once_with(["/bin/ls", "-lde", "/case/payload"], 8)
        host.journal.assert_called_once()

    def test_acl_check_refuses_acl_marker_extra_lines_and_unparseable_output(self):
        for output in (b"drwx------+ 2 user staff 64 Dec 2 payload\n",
                       b"drwx------ 2 user staff 64 Dec 2 payload\n0: user:deny delete\n",
                       b"unexpected output\nsecond line\n"):
            host = mock.Mock()
            host.run.return_value = {"stdout": output}
            with self.subTest(output=output), self.assertRaisesRegex(
                    CustodyError, "extended ACL or unknown ACL inspection"):
                mounted_host.acl_clean(host, "/case/payload")
            host.journal.assert_not_called()

    def test_busy_or_uncertain_normal_detach_does_not_retry(self):
        host = mock.Mock()
        host.run.side_effect = CustodyError("detach busy; preserve")
        expected = {"device": "/dev/disk10s1", "volume_uuid": "x",
                    "backing": {}, "payload": {}}
        with mock.patch.object(mounted_host, "attest", return_value=expected), \
             mock.patch.object(mounted_host, "unused") as unused:
            with self.assertRaisesRegex(CustodyError, "detach busy"):
                mounted_host.detach(host, "/case", {}, expected)
        host.run.assert_called_once_with(["/usr/bin/hdiutil", "detach", "/dev/disk10s1"], 30)
        unused.assert_not_called()


if __name__ == "__main__":
    unittest.main()
