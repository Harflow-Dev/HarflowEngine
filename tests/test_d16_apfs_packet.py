"""APFS packet selection is digest checked before policy validation."""
import hashlib
import errno
import io
import json
import os
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from contextlib import redirect_stdout
from unittest import mock

from d16_runtime import apfs_packet, apfs_restore, apfs_volume, mounted_host
from d16_runtime.policy import CustodyError

import d16_owner


def setUpModule():
    d16_owner.use_current_owner()


class ApfsPacketTests(unittest.TestCase):
    def _candidate(self):
        return {
            'version': 3, 'policy': 'apfs-restoration-no-engine-v3', 'uid': 503,
            'platform': 'Darwin', 'machine': 'arm64',
            'parent': {'path': '/private/home/parent', 'device': 1, 'inode': 2},
            'case': '/private/home/parent/apfs-test', 'python': apfs_packet.PYTHON_PINS,
            'source_manifest': {}, 'source_commit': 'a' * 40,
            'constants': dict(apfs_packet.CONSTANTS),
        }

    def test_v3_packet_pins_exact_errno_admission_and_rejects_older_versions(self):
        self.assertEqual(apfs_packet.CONSTANTS['chunk_bytes'], apfs_volume.CHUNK)
        self.assertEqual(apfs_packet.CONSTANTS['pressure_admission'],
                         'exact-filler-write-enospc')
        self.assertEqual(apfs_packet.CONSTANTS['fine_chunk_bytes'], 768 * 1024)
        self.assertEqual(apfs_packet.CONSTANTS['switch_bytes'], 32 * apfs_volume.MIB)
        self.assertEqual(apfs_packet.CONSTANTS['reserve_requests'], 32)
        self.assertEqual(apfs_packet.CONSTANTS['filler_requests'], 992)
        self.assertEqual(apfs_packet.CONSTANTS['max_requests'], 1024)
        self.assertEqual(apfs_packet.CONSTANTS['max_requested_bytes'], apfs_volume.IMAGE)

        for version, policy in ((1, 'apfs-restoration-no-engine-v1'),
                                 (2, 'apfs-restoration-no-engine-v2')):
            with self.subTest(version=version):
                stale = self._candidate()
                stale.update(version=version, policy=policy)
                with self.assertRaisesRegex(CustodyError, 'APFS packet policy/constants'):
                    apfs_packet.validate_packet(stale)

    def test_v3_packet_refuses_tampered_schedule_or_admission_mode(self):
        for key, value in (('fine_chunk_bytes', apfs_packet.CONSTANTS['fine_chunk_bytes'] // 2),
                           ('switch_bytes', apfs_packet.CONSTANTS['switch_bytes'] + 1),
                           ('max_requested_bytes', apfs_packet.CONSTANTS['max_requested_bytes'] + 1),
                           ('pressure_admission', 'low-capacity-only')):
            with self.subTest(key=key):
                candidate = self._candidate()
                candidate['constants'][key] = value
                with self.assertRaisesRegex(CustodyError, 'APFS packet policy/constants'):
                    apfs_packet.validate_packet(candidate)

    def test_matching_v3_packet_cli_is_static_and_never_selects_execution(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            parent = root / 'home' / 'parent'
            packet = self._candidate()
            packet['parent'] = {'path': str(parent), 'device': 1, 'inode': 2}
            packet['case'] = str(parent / 'apfs-static-check')
            packet['source_manifest'] = {'pinned': 'b' * 64}
            packet_bytes = json.dumps(packet, separators=(',', ':')).encode()
            packet_path = root / 'packet.json'
            packet_path.write_bytes(packet_bytes)
            stdout = io.StringIO()
            with mock.patch.object(apfs_packet.os, 'getuid', return_value=503), \
                 mock.patch.object(apfs_packet.platform, 'system', return_value='Darwin'), \
                 mock.patch.object(apfs_packet.platform, 'machine', return_value='arm64'), \
                 mock.patch.object(apfs_packet.sys, 'version_info', (3, 13, 5)), \
                 mock.patch.object(apfs_packet.sys, 'executable', apfs_packet.STUB), \
                 mock.patch.object(apfs_packet.pwd, 'getpwuid', return_value=SimpleNamespace(
                     pw_dir=str(parent.parent))), \
                 mock.patch.object(apfs_packet, 'private_directory', return_value={
                     'device': 1, 'inode': 2}), \
                 mock.patch.object(apfs_packet, 'read_bound', return_value=packet_bytes), \
                 mock.patch.object(apfs_packet, 'pin'), \
                 mock.patch.object(apfs_packet, 'source_manifest', return_value=packet['source_manifest']), \
                 mock.patch.object(mounted_host, 'inspect_acl'), \
                 mock.patch.object(apfs_restore, 'execute') as execute, \
                 redirect_stdout(stdout):
                status = apfs_restore.main(['--packet', str(packet_path)])

            receipt = json.loads(stdout.getvalue())
            self.assertEqual(status, 0)
            self.assertEqual(receipt['status'], 'static_validated')
            self.assertEqual(receipt['packet_sha256'], hashlib.sha256(packet_bytes).hexdigest())
            self.assertFalse(receipt['effects'])
            self.assertFalse(receipt['owner_approval'])
            execute.assert_not_called()

    def test_wrong_selected_digest_refuses_before_packet_validation(self):
        with tempfile.TemporaryDirectory() as temporary:
            packet = Path(temporary) / 'packet.json'
            packet.write_bytes(b'{"version":1}\n')
            wrong = hashlib.sha256(b'different packet').hexdigest()
            with mock.patch.object(apfs_packet, 'validate_packet') as validate:
                with self.assertRaisesRegex(CustodyError, 'exact packet SHA differs'):
                    apfs_packet.load_packet(packet, wrong)
            validate.assert_not_called()

    def test_symlink_packet_is_rejected_without_following_it(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            target = root / 'target.json'
            target.write_bytes(b'{}')
            link = root / 'packet.json'
            link.symlink_to(target)
            with self.assertRaisesRegex(CustodyError, 'bounded input open/read/stat failed') as caught:
                apfs_packet.load_packet(link)
            self.assertEqual(caught.exception.__cause__.errno, errno.ELOOP)

    def test_fifo_packet_is_rejected_by_metadata_without_reading(self):
        with tempfile.TemporaryDirectory() as temporary:
            fifo = Path(temporary) / 'packet.json'
            os.mkfifo(fifo)
            with mock.patch.object(apfs_packet.os, 'read') as read:
                with self.assertRaisesRegex(CustodyError, 'bounded input type/owner/links/size'):
                    apfs_packet.load_packet(fifo)
            read.assert_not_called()


if __name__ == '__main__':
    unittest.main()
