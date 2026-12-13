"""Restoration capacity observations and entry admission fail closed."""
import os
import tempfile
import unittest
from types import SimpleNamespace
from unittest import mock

from d16_runtime import apfs_volume as volume
from d16_runtime.policy import CustodyError

import d16_owner


def setUpModule():
    d16_owner.use_current_owner()


def _capacity(*, size=4096, blocks=100, available=50):
    return SimpleNamespace(f_frsize=size, f_blocks=blocks, f_bavail=available)


class ApfsVolumeTests(unittest.TestCase):
    def test_descriptor_entry_binds_held_fd_to_named_inode_and_expected_size(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = os.open(temporary, os.O_RDONLY | os.O_DIRECTORY)
            device = os.fstat(root).st_dev
            filler_fd, registered = volume.create(root, 'filler', device)
            reserve_fd, _reserve = volume.create(root, 'reserve', device)
            try:
                data = b'held descriptor witness'
                self.assertEqual(os.write(filler_fd, data), len(data))
                os.fsync(filler_fd)
                expected = volume.entry(root, 'filler', device, registered)
                self.assertEqual(volume.descriptor_entry(
                    filler_fd, root, 'filler', device, registered, len(data)), expected)

                with self.assertRaisesRegex(CustodyError, 'allocation size evidence differs'):
                    volume.descriptor_entry(filler_fd, root, 'filler', device,
                                             registered, len(data) + 1)
                with self.assertRaisesRegex(CustodyError, 'held allocation descriptor differs'):
                    volume.descriptor_entry(reserve_fd, root, 'filler', device,
                                             registered, len(data))
                with self.assertRaisesRegex(CustodyError, 'registered entry identity changed'):
                    volume.descriptor_entry(filler_fd, root, 'filler', device,
                                             dict(registered, inode=registered['inode'] + 1), len(data))
            finally:
                os.close(reserve_fd)
                os.close(filler_fd)
                os.close(root)

    def test_raw_capacity_is_exact_and_bounded(self):
        self.assertEqual(volume.capacity_value(_capacity()), {
            'block_size': 4096, 'available': 204800, 'total': 409600,
        })
        with self.assertRaisesRegex(CustodyError, 'raw volume exceeds'):
            volume.capacity_value(_capacity(size=volume.IMAGE), maximum=volume.IMAGE)

    def test_unknown_or_inconsistent_capacity_refuses(self):
        for value in (_capacity(size=0), _capacity(blocks=-1),
                      _capacity(blocks=10, available=11),
                      SimpleNamespace(f_frsize=4096, f_blocks=True, f_bavail=1)):
            with self.subTest(value=value), self.assertRaisesRegex(CustodyError, 'unknown raw capacity'):
                volume.capacity_value(value)

    def test_host_floor_and_identity_are_enforced(self):
        with tempfile.TemporaryFile() as host:
            opened = os.fstat(host.fileno())
            expected = {'device': opened.st_dev, 'inode': opened.st_ino}
            with mock.patch.object(volume.os, 'fstatvfs', return_value=_capacity(available=1)):
                with self.assertRaisesRegex(CustodyError, 'host capacity floor'):
                    volume.capacity_host(host.fileno(), expected)
            with self.assertRaisesRegex(CustodyError, 'host identity drift'):
                volume.capacity_host(host.fileno(), {'device': -1, 'inode': opened.st_ino})

    def test_only_registered_regular_single_link_entries_are_admitted(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = os.open(temporary, os.O_RDONLY | os.O_DIRECTORY)
            try:
                fd, identity = volume.create(root, 'reserve', os.fstat(root).st_dev)
                os.close(fd)
                self.assertEqual(volume.entry(root, 'reserve', identity['device']), identity)
                with self.assertRaisesRegex(CustodyError, 'unregistered entry'):
                    volume.entry(root, 'surprise', identity['device'])
                with self.assertRaisesRegex(CustodyError, 'registered entry identity changed'):
                    volume.entry(root, 'reserve', identity['device'],
                                 dict(identity, inode=identity['inode'] + 1))
                with self.assertRaises(FileExistsError):
                    volume.create(root, 'reserve', identity['device'])
            finally:
                os.close(root)

    def test_symlink_entry_and_unexpected_inventory_refuse(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = os.open(temporary, os.O_RDONLY | os.O_DIRECTORY)
            try:
                os.symlink('missing', 'filler', dir_fd=root)
                with self.assertRaisesRegex(CustodyError, 'untrusted single-link'):
                    volume.entry(root, 'filler', os.fstat(root).st_dev)
                os.unlink('filler', dir_fd=root)
                extra = os.open('unexpected', os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600, dir_fd=root)
                os.close(extra)
                with self.assertRaisesRegex(CustodyError, 'unexpected restoration paths'):
                    volume.inventory(root, namespace=True)
            finally:
                os.close(root)


if __name__ == '__main__':
    unittest.main()
