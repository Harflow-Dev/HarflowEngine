"""APFS packet selection is digest checked before policy validation."""
import hashlib
import errno
import os
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from d16_runtime import apfs_packet
from d16_runtime.policy import CustodyError


class ApfsPacketTests(unittest.TestCase):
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
