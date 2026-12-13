"""Packet identity, digest, and single-case reservation tests."""
import hashlib
import json
import os
from pathlib import Path
import tempfile
import threading
import unittest
from unittest import mock

from d16_runtime import mounted_packet
from d16_runtime.policy import CustodyError

import d16_owner


def setUpModule():
    d16_owner.use_current_owner()


class MountedPacketTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        root = Path(self.temporary.name)
        self.parent = root / "case-parent"
        self.parent.mkdir(mode=0o700)
        self.parent.chmod(0o700)
        value = self.parent.stat()
        self.packet = {
            "version": 1, "uid": 503, "platform": "Darwin", "machine": "arm64",
            "python": {"path": "/python", "sha256": "a" * 64, "version": "3.13.5"},
            "parent": {"path": str(self.parent), "device": value.st_dev, "inode": value.st_ino},
            "case": str(self.parent / "case-stdout-control"),
            "subject_source_commit": "b" * 40, "harness_source_commit": "c" * 40,
            "source_manifest": {}, "pins": {}, "policy": "healthy-no-fill-v1",
        }

    def _account(self):
        return mock.Mock(pw_dir=str(self.parent.parent))

    def valid_packet(self):
        with mock.patch.object(mounted_packet.os, "getuid", return_value=503), \
             mock.patch.object(mounted_packet.platform, "system", return_value="Darwin"), \
             mock.patch.object(mounted_packet.platform, "machine", return_value="arm64"), \
             mock.patch.object(mounted_packet.pwd, "getpwuid", return_value=self._account()), \
             mock.patch("d16_runtime.mounted_host.inspect_acl"), \
             mock.patch.object(mounted_packet, "_pins"):
            return mounted_packet.validate_packet(self.packet)

    def test_validates_exact_packet_and_rejects_platform_policy_drift(self):
        with mock.patch.object(mounted_packet.os, "getuid", return_value=503), \
             mock.patch.object(mounted_packet.platform, "system", return_value="Darwin"), \
             mock.patch.object(mounted_packet.platform, "machine", return_value="arm64"), \
             mock.patch.object(mounted_packet.pwd, "getpwuid", return_value=self._account()), \
             mock.patch("d16_runtime.mounted_host.inspect_acl"), \
             mock.patch.object(mounted_packet, "_pins"):
            self.assertIs(mounted_packet.validate_packet(self.packet), self.packet)
            for key, value in (("uid", 502), ("machine", "x86_64"),
                               ("policy", "allow-fill")):
                invalid = dict(self.packet)
                invalid[key] = value
                with self.subTest(key=key), self.assertRaises(CustodyError):
                    mounted_packet.validate_packet(invalid)

    def test_refuses_changed_parent_identity_and_nonfresh_case(self):
        with mock.patch.object(mounted_packet.os, "getuid", return_value=503), \
             mock.patch.object(mounted_packet.platform, "system", return_value="Darwin"), \
             mock.patch.object(mounted_packet.platform, "machine", return_value="arm64"), \
             mock.patch.object(mounted_packet.pwd, "getpwuid", return_value=self._account()), \
             mock.patch("d16_runtime.mounted_host.inspect_acl"), \
             mock.patch.object(mounted_packet, "_pins"):
            changed = dict(self.packet)
            changed["parent"] = dict(self.packet["parent"], inode=-1)
            with self.assertRaisesRegex(CustodyError, "parent identity"):
                mounted_packet.validate_packet(changed)
            case = Path(self.packet["case"])
            case.mkdir(mode=0o700)
            with self.assertRaisesRegex(CustodyError, "fresh exact direct child"):
                mounted_packet.validate_packet(self.packet)

    def test_packet_digest_is_required_for_execution_and_replay_fails(self):
        self.valid_packet()
        packet_path = self.parent / "packet.json"
        packet_path.write_text(json.dumps(self.packet), encoding="utf-8")
        digest = hashlib.sha256(packet_path.read_bytes()).hexdigest()
        with mock.patch.object(mounted_packet.os, "getuid", return_value=503), \
             mock.patch.object(mounted_packet.platform, "system", return_value="Darwin"), \
             mock.patch.object(mounted_packet.platform, "machine", return_value="arm64"), \
             mock.patch.object(mounted_packet.pwd, "getpwuid", return_value=self._account()), \
             mock.patch("d16_runtime.mounted_host.inspect_acl"), \
             mock.patch.object(mounted_packet, "_pins"):
            with self.assertRaisesRegex(CustodyError, "execute packet SHA differs"):
                mounted_packet.load_packet(packet_path, "0" * 64)
            mounted_packet.reserve_case(self.packet)
            with self.assertRaises(CustodyError):
                mounted_packet.reserve_case(self.packet)
            with self.assertRaisesRegex(CustodyError, "execute packet SHA differs"):
                mounted_packet.load_packet(packet_path, "0" * 64)
            self.assertEqual(hashlib.sha256(packet_path.read_bytes()).hexdigest(), digest)

    def test_concurrent_exact_case_reservation_has_single_winner(self):
        self.valid_packet()
        barrier = threading.Barrier(2)
        results = []
        acl_check = mock.Mock()

        def reserve():
            barrier.wait(timeout=2)
            try:
                results.append(("ok", mounted_packet.reserve_case(self.packet, acl_check=acl_check)))
            except (CustodyError, FileExistsError) as error:
                results.append(("refused", error))

        threads = [threading.Thread(target=reserve) for _ in range(2)]
        with mock.patch.object(mounted_packet.os, "getuid", return_value=503), \
             mock.patch.object(mounted_packet.platform, "system", return_value="Darwin"), \
             mock.patch.object(mounted_packet.platform, "machine", return_value="arm64"), \
             mock.patch.object(mounted_packet.pwd, "getpwuid", return_value=self._account()), \
             mock.patch.object(mounted_packet, "_pins"):
            for thread in threads:
                thread.start()
            for thread in threads:
                thread.join(timeout=3)
        self.assertTrue(all(not thread.is_alive() for thread in threads))
        self.assertEqual([kind for kind, _ in results].count("ok"), 1)
        self.assertEqual(Path(self.packet["case"]).stat().st_mode & 0o777, 0o700)


if __name__ == "__main__":
    unittest.main()
