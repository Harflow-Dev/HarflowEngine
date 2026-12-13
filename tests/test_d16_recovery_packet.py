"""Static no-effect checks for the synthetic recovery packet."""
import hashlib
import json
import os
from pathlib import Path
import tempfile
import unittest
from unittest import mock

from d16_runtime import recovery_packet
from d16_runtime.policy import CustodyError

import d16_owner


def setUpModule():
    d16_owner.use_current_owner()


_DEFAULT_REVIEWED_SHA = object()


class RecoveryPacketTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.home = Path(self.temp.name)
        self.parent = self.home / "private"
        self.parent.mkdir(mode=0o700)
        self.parent.chmod(0o700)
        stat = self.parent.stat()
        self.packet = {
            "version": 2, "policy": "synthetic-recovery-only-v2", "uid": 503,
            "platform": "Darwin", "machine": "arm64",
            "parent": {"path": str(self.parent), "device": stat.st_dev,
                       "inode": stat.st_ino},
            "case": str(self.parent / "recovery-run1"),
            "python": recovery_packet.PYTHON_PINS,
            "observer": {"path": "/scratch/observer",
                         "sha256": recovery_packet.REVIEWED_OBSERVER_SHA256},
            "source_manifest": {"recovery.py": "3" * 64},
            "source_commit": "a" * 40, "cases": ["A", "B", "C", "D"],
        }

    def validate(self, packet=None, executable=None, reviewed_sha=_DEFAULT_REVIEWED_SHA):
        if reviewed_sha is _DEFAULT_REVIEWED_SHA:
            reviewed_sha = self.packet["observer"]["sha256"]
        with mock.patch.object(recovery_packet.os, "getuid", return_value=503), \
             mock.patch.object(recovery_packet.platform, "system", return_value="Darwin"), \
             mock.patch.object(recovery_packet.platform, "machine", return_value="arm64"), \
             mock.patch.object(recovery_packet.sys, "version_info", (3, 13, 5)), \
             mock.patch.object(recovery_packet.sys, "executable",
                               executable or recovery_packet.STUB), \
             mock.patch.object(recovery_packet.pwd, "getpwuid",
                               return_value=mock.Mock(pw_dir=str(self.home))), \
             mock.patch.object(recovery_packet.Path, "resolve", autospec=True,
                               side_effect=lambda path, *a, **k: path), \
             mock.patch.object(recovery_packet, "private_directory",
                               return_value={"device": self.packet["parent"]["device"],
                                             "inode": self.packet["parent"]["inode"]}), \
             mock.patch.object(recovery_packet, "source_manifest",
                               return_value=self.packet["source_manifest"]), \
             mock.patch.object(recovery_packet, "REVIEWED_OBSERVER_SHA256",
                               reviewed_sha), \
             mock.patch.object(recovery_packet, "pin") as pin, \
             mock.patch("d16_runtime.mounted_host.inspect_acl") as acl:
            result = recovery_packet.validate_packet(packet or self.packet)
        return result, pin, acl

    def test_static_validation_is_closed_and_has_no_launch_or_case_effect(self):
        case = Path(self.packet["case"])
        result, pin, acl = self.validate()
        self.assertIs(result, self.packet)
        self.assertFalse(case.exists())
        self.assertEqual(pin.call_count, 3)
        self.assertEqual(acl.call_count, 1)
        for key, value in (("policy", "allow-fill"), ("machine", "x86_64"),
                           ("source_commit", "bad"), ("cases", ["A"]),
                           ("version", 1), ("policy", "synthetic-recovery-only-v1")):
            changed = dict(self.packet, **{key: value})
            with self.subTest(key=key), self.assertRaises(CustodyError):
                self.validate(changed)
        extra = dict(self.packet, launcher="must-not-run")
        with self.assertRaisesRegex(CustodyError, "packet fields"):
            self.validate(extra)
        self.assertFalse(case.exists())

    def test_unpinned_corrected_observer_is_refused(self):
        with self.assertRaisesRegex(CustodyError, "reviewed observer digest"):
            self.validate(reviewed_sha=None)
        stale = dict(self.packet)
        stale["observer"] = dict(self.packet["observer"],
                                  sha256="25ab0752dddf69b2cd14febbebb81565a5b316b837fdf689bcbaf726b3ada5b7")
        with self.assertRaisesRegex(CustodyError, "reviewed observer digest"):
            self.validate(stale)

    def test_stub_is_pinned_cli_interpreter_but_process_executable_pin_must_match(self):
        self.validate()
        with self.assertRaisesRegex(CustodyError, "running Python executable differs"):
            self.validate(executable=recovery_packet.EXECUTABLE)
        wrong = dict(self.packet)
        wrong["python"] = {**recovery_packet.PYTHON_PINS,
                           "stub": {"path": recovery_packet.STUB, "sha256": "f" * 64}}
        with self.assertRaisesRegex(CustodyError, "running Python executable differs"):
            self.validate(wrong)
        self.assertFalse(Path(self.packet["case"]).exists())

    def test_exact_packet_digest_and_exclusive_case_reservation(self):
        path = self.parent / "packet.json"
        path.write_text(json.dumps(self.packet), encoding="utf-8")
        digest = hashlib.sha256(path.read_bytes()).hexdigest()
        with mock.patch.object(recovery_packet, "validate_packet", return_value=self.packet) as validate:
            self.assertEqual(recovery_packet.load_packet(path, digest), self.packet)
            with self.assertRaisesRegex(CustodyError, "packet digest"):
                recovery_packet.load_packet(path, "0" * 64)
            validate.assert_called_once()
        with mock.patch.object(recovery_packet, "validate_packet", return_value=self.packet):
            reserved = recovery_packet.reserve_case(self.packet, acl_check=mock.Mock())
            self.assertEqual(reserved, Path(self.packet["case"]))
            self.assertEqual(reserved.stat().st_mode & 0o777, 0o700)
            with self.assertRaises(FileExistsError):
                recovery_packet.reserve_case(self.packet, acl_check=mock.Mock())
        self.assertEqual(hashlib.sha256(path.read_bytes()).hexdigest(), digest)


if __name__ == "__main__":
    unittest.main()
