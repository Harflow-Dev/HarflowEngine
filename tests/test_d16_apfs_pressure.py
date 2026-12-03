"""Pressure writes stop on short writes or ENOSPC and close once."""
import errno
import os
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

from d16_runtime import apfs_pressure, apfs_volume
from d16_runtime.apfs_budget import Budget
from d16_runtime.policy import CustodyError


class ApfsPressureTests(unittest.TestCase):

    def test_short_and_enospc_writes_are_recorded_without_retry(self):
        for failure in ('short', 'enospc'):
            with self.subTest(failure=failure), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                mount_fd = os.open(root, os.O_RDONLY | os.O_DIRECTORY)
                namespace_fd, namespace = apfs_volume.open_namespace(
                    mount_fd, {'device': os.fstat(mount_fd).st_dev, 'inode': os.fstat(mount_fd).st_ino})
                identities = {
                    'mount': {'device': os.fstat(mount_fd).st_dev, 'inode': os.fstat(mount_fd).st_ino},
                    'namespace': namespace,
                }
                budget = Budget()
                budget.enter('pressure')
                events = []
                calls = []
                original_write = os.write

                def write(fd, data):
                    calls.append(len(data))
                    if failure == 'enospc':
                        raise OSError(errno.ENOSPC, 'scratch full')
                    return original_write(fd, data[:4])

                try:
                    with mock.patch.object(apfs_pressure.os, 'write', side_effect=write), \
                         mock.patch.object(apfs_pressure.volume, 'capacity_fd', return_value={
                             'available': 900 * apfs_volume.MIB, 'total': apfs_volume.IMAGE,
                             'block_size': 4096}):
                        result = apfs_pressure.allocate(
                            'filler', 992, mount_fd, namespace_fd, identities, budget,
                            lambda event, **fields: events.append((event, fields)), lambda: {},
                            stop_at_low=True)
                finally:
                    os.close(namespace_fd)
                    os.close(mount_fd)
                self.assertEqual(len(calls), 1)
                self.assertTrue(result['closed'])
                self.assertEqual(result['writes'], 1)
                self.assertEqual(len(result['errors']), 1)
                self.assertEqual(result['errors'][0]['stage'], 'write')
                if failure == 'enospc':
                    self.assertIn('scratch full', result['errors'][0]['error'])
                else:
                    self.assertEqual(result['errors'][0]['error'], 'short write')
                self.assertEqual(sum(event == 'close-result' for event, _ in events), 1)
                self.assertEqual(sum(event == 'settled-allocation' for event, _ in events), 1)

    def test_reserve_removal_preserves_full_filler_identity(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            mount_fd = os.open(root, os.O_RDONLY | os.O_DIRECTORY)
            mount_identity = {'device': os.fstat(mount_fd).st_dev, 'inode': os.fstat(mount_fd).st_ino}
            namespace_fd, namespace = apfs_volume.open_namespace(mount_fd, mount_identity)
            identities = {'mount': mount_identity, 'namespace': namespace}
            reserve_fd, reserve_identity = apfs_volume.create(namespace_fd, 'reserve', mount_identity['device'])
            os.close(reserve_fd)
            filler_fd, filler_identity = apfs_volume.create(namespace_fd, 'filler', mount_identity['device'])
            os.write(filler_fd, b'scratch allocation')
            os.fsync(filler_fd)
            os.close(filler_fd)
            filler_before = apfs_volume.entry(namespace_fd, 'filler', mount_identity['device'], filler_identity)
            budget = Budget()
            budget.enter('restoration')
            try:
                apfs_pressure.remove('reserve', reserve_identity, mount_fd, namespace_fd,
                                     identities, budget, lambda *_args, **_kwargs: None, lambda: None)
                self.assertEqual(apfs_volume.entry(namespace_fd, 'filler', mount_identity['device']),
                                 filler_before)
                self.assertTrue(apfs_volume.absent(namespace_fd, 'reserve'))
            finally:
                os.close(namespace_fd)
                os.close(mount_fd)

    def test_host_journal_enospc_is_not_reported_as_raw_pressure_enospc(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            mount_fd = os.open(root, os.O_RDONLY | os.O_DIRECTORY)
            namespace_fd, namespace = apfs_volume.open_namespace(
                mount_fd, {'device': os.fstat(mount_fd).st_dev, 'inode': os.fstat(mount_fd).st_ino})
            identities = {
                'mount': {'device': os.fstat(mount_fd).st_dev, 'inode': os.fstat(mount_fd).st_ino},
                'namespace': namespace,
            }
            budget = Budget()
            budget.enter('pressure')
            calls = []
            def raw_enospc(fd, data):
                calls.append('raw-write')
                raise OSError(errno.ENOSPC, 'mounted volume full')

            def journal(event, **fields):
                calls.append(event)
                if event == 'write-result':
                    raise OSError(errno.ENOSPC, 'host journal full')

            try:
                with mock.patch.object(apfs_pressure.os, 'write', side_effect=raw_enospc), \
                     mock.patch.object(apfs_pressure.volume, 'capacity_fd', return_value={
                         'available': 900 * apfs_volume.MIB, 'total': apfs_volume.IMAGE,
                         'block_size': 4096}):
                    with self.assertRaisesRegex(OSError, 'host journal full'):
                        apfs_pressure.allocate('filler', 992, mount_fd, namespace_fd,
                                               identities, budget, journal, lambda: {},
                                               stop_at_low=True)
            finally:
                os.close(namespace_fd)
                os.close(mount_fd)
            self.assertEqual(calls.count('raw-write'), 1)
            self.assertNotIn('settled-allocation', calls)

    def test_capacity_above_threshold_after_poll_deadline_is_not_accepted(self):
        now = [0]
        samples = iter(({'available': 1}, {'available': 100}))
        budget = SimpleNamespace(check=lambda: 600)

        def sleep(_seconds):
            now[0] += 11

        with mock.patch.object(apfs_pressure.volume, 'namespace_checkpoint', return_value=({}, {})), \
             mock.patch.object(apfs_pressure.volume, 'capacity_fd', side_effect=lambda _fd: next(samples)), \
             mock.patch.object(apfs_pressure.volume, 'absent', return_value=True), \
             mock.patch.object(apfs_pressure.volume, 'entry', return_value={}):
            with self.assertRaisesRegex(CustodyError, 'recovery local deadline; preserve'):
                apfs_pressure.recovered(10, 11, {'mount': {}, 'namespace': {}}, budget,
                                        lambda *_args, **_kwargs: None, 50, 'reserve-removed',
                                        clock=lambda: now[0], sleep=sleep)

    def test_failed_reserve_recovery_never_unlinks_filler(self):
        reserve = dict(identity={'allocated': apfs_volume.RESERVE}, errors=[], closed=True,
                       actual=apfs_volume.RESERVE, writes=32,
                       requested_bytes=apfs_volume.RESERVE)
        filler = dict(identity={'allocated': apfs_volume.IMAGE},
                      errors=[{'stage': 'write', 'errno': errno.ENOSPC}],
                      closed=True, actual=apfs_volume.IMAGE, writes=992,
                      requested_bytes=apfs_volume.IMAGE - apfs_volume.RESERVE)
        samples = iter(({'available': 600 * apfs_volume.MIB},
                        {'available': 600 * apfs_volume.MIB},
                        {'available': apfs_volume.LOW}))
        budget = Budget()
        with mock.patch.object(apfs_pressure, 'sample', side_effect=lambda *_a, **_k: next(samples)), \
             mock.patch.object(apfs_pressure, 'allocate', side_effect=(reserve, filler)), \
             mock.patch.object(apfs_pressure, '_checkpoint'), \
             mock.patch.object(apfs_pressure.volume, 'entry'), \
             mock.patch.object(apfs_pressure, 'remove') as remove, \
             mock.patch.object(apfs_pressure, 'recovered',
                               side_effect=CustodyError('reserve gain not observed')):
            with self.assertRaisesRegex(CustodyError, 'reserve gain not observed'):
                apfs_pressure.exercise(10, 11, {'mount': {'device': 7}, 'namespace': {}}, budget,
                                       lambda *_a, **_k: None,
                                       lambda: {'available': 2 * apfs_volume.IMAGE}, lambda: None)
        remove.assert_called_once()
        self.assertEqual(remove.call_args.args[0], 'reserve')


if __name__ == '__main__':
    unittest.main()
