"""Mounted image command ordering with a scratch-only injected host."""
import plistlib
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from d16_runtime import mounted_host, mounted_commands
from d16_runtime.mounted_packet import private_directory

import d16_owner


def setUpModule():
    d16_owner.use_current_owner()


class _Host:
    def __init__(self, mount):
        self.mount = Path(mount)
        self.calls = []
        self.events = []
        self.info_scope = None

    def run(self, argv, timeout, **kwargs):
        self.calls.append((argv, timeout))
        if argv[1] == "create":
            Path(argv[-1]).write_bytes(b"fixture image bytes")
            return {"stdout": b"", "stderr": b"", "code": 0}
        reply = {"system-entities": [{"mount-point": str(self.mount),
                                     "dev-entry": "/dev/disk10s1"}]}
        return {"stdout": plistlib.dumps(reply), "stderr": b"", "code": 0}

    def journal(self, event, **values):
        self.events.append((event, values))


class MountedImageTests(unittest.TestCase):
    def test_create_mount_uses_fixed_create_then_attach_commands_without_process_spawn(self):
        with tempfile.TemporaryDirectory() as temporary:
            base = Path(temporary) / "case"
            mount = base / "state" / "private-payload"
            mount.mkdir(parents=True, mode=0o700)
            mount.chmod(0o700)
            host = _Host(mount)
            with mock.patch.object(mounted_host, "unused") as unused, \
                 mock.patch.object(mounted_host, "_private_mounted"), \
                 mock.patch.object(mounted_host, "acl_clean"), \
                 mock.patch.object(mounted_host, "capacity", return_value={
                     "available": 600 * 1024 * 1024, "total": 1024 ** 3}), \
                 mock.patch.object(mounted_host, "attest") as attest, \
                 mock.patch.object(mounted_host.os, "statvfs", return_value=mock.Mock(
                     f_bavail=3, f_frsize=1024 ** 3)), \
                 mock.patch.object(mounted_commands.subprocess, "Popen",
                                   side_effect=AssertionError("real process spawn")):
                def attested(controller, root):
                    backing = root / "healthy.dmg"
                    return {"device": "/dev/disk10s1", "volume_uuid": "fixture",
                            "backing": mounted_host.backing_identity(backing, root),
                            "payload": private_directory(mount),
                            "capacity": {"available": 600 * 1024 * 1024,
                                         "total": 1024 ** 3}}

                attest.side_effect = attested
                underlying, result = mounted_host.create_mount(host, base)

            self.assertEqual(underlying, private_directory(mount))
            self.assertEqual(result["device"], "/dev/disk10s1")
            self.assertEqual([call[0][1] for call in host.calls], ["create", "attach"])
            self.assertEqual(host.calls[0], (["/usr/bin/hdiutil", "create", "-size", "1g",
                "-fs", "APFS", "-volname", "D16-healthy", "-type", "UDIF",
                str(base / "healthy.dmg")], 30))
            self.assertEqual(host.calls[1], (["/usr/bin/hdiutil", "attach", "-plist", "-nobrowse",
                "-owners", "on", "-mountpoint", str(mount), str(base / "healthy.dmg")], 30))
            self.assertEqual(unused.call_count, 2)
            self.assertEqual(host.events[-1][0], "initial-inventory")


if __name__ == "__main__":
    unittest.main()
