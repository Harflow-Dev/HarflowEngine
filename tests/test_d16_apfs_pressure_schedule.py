"""Finer APFS pressure writes switch on bounded capacity evidence."""
import errno
import os
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from d16_runtime import apfs_pressure, apfs_volume
from d16_runtime.apfs_budget import Budget
from d16_runtime.policy import CustodyError

import d16_owner


def setUpModule():
    d16_owner.use_current_owner()


class ApfsPressureScheduleTests(unittest.TestCase):
    def test_filler_switches_at_the_prewrite_sample_and_keeps_fine_size_after_rebound(self):
        cases = (
            ('initial-boundary', apfs_volume.SWITCH,
             [apfs_volume.SWITCH + 4096, apfs_volume.LOW],
             [apfs_volume.FINE_CHUNK, apfs_volume.FINE_CHUNK], 0),
            ('per-write-boundary', apfs_volume.SWITCH + 4096,
             [apfs_volume.SWITCH, apfs_volume.SWITCH + apfs_volume.MIB, apfs_volume.LOW],
             [apfs_volume.CHUNK, apfs_volume.FINE_CHUNK, apfs_volume.FINE_CHUNK], 1),
        )
        for label, initial, samples, expected_sizes, switch_index in cases:
            with self.subTest(label=label), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                mount_fd = os.open(root, os.O_RDONLY | os.O_DIRECTORY)
                namespace_fd, namespace = apfs_volume.open_namespace(
                    mount_fd, {'device': os.fstat(mount_fd).st_dev, 'inode': os.fstat(mount_fd).st_ino})
                identities = {
                    'mount': {'device': os.fstat(mount_fd).st_dev, 'inode': os.fstat(mount_fd).st_ino},
                    'namespace': namespace,
                }
                capacity_samples = iter(samples)
                events = []
                try:
                    with mock.patch.object(apfs_pressure.volume, 'capacity_fd', side_effect=lambda _fd: {
                        'available': next(capacity_samples), 'total': apfs_volume.IMAGE,
                        'block_size': 4096}):
                        result = apfs_pressure.allocate(
                            'filler', apfs_volume.FILLER_REQUESTS, mount_fd, namespace_fd,
                            identities, Budget(),
                            lambda event, **fields: events.append((event, fields)), lambda: {},
                            stop_at_low=True,
                            initial_capacity={'available': initial, 'total': apfs_volume.IMAGE,
                                              'block_size': 4096})
                finally:
                    os.close(namespace_fd)
                    os.close(mount_fd)

                intents = [fields for event, fields in events if event == 'write-intent']
                results = [fields for event, fields in events if event == 'write-result']
                switches = [fields for event, fields in events if event == 'pressure-size-switch']
                self.assertEqual([item['requested'] for item in intents], expected_sizes)
                self.assertEqual([item['requested'] for item in results], expected_sizes)
                self.assertEqual([item['actual'] for item in results], expected_sizes)
                self.assertEqual(result['writes'], len(expected_sizes))
                self.assertEqual(result['actual'], sum(expected_sizes))
                self.assertEqual(result['requested_bytes'], sum(expected_sizes))
                self.assertEqual(len(switches), 1)
                self.assertEqual(switches[0]['index'], switch_index)
                self.assertEqual(switches[0]['sample']['available'], apfs_volume.SWITCH)
                self.assertEqual(switches[0]['previous'], apfs_volume.CHUNK)
                self.assertEqual(switches[0]['requested'], apfs_volume.FINE_CHUNK)

    def test_prepressure_low_or_unknown_capacity_refuses_before_filler_creation(self):
        for capacity in ('low', 'unknown'):
            with self.subTest(capacity=capacity), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                mount_fd = os.open(root, os.O_RDONLY | os.O_DIRECTORY)
                namespace_fd, namespace = apfs_volume.open_namespace(
                    mount_fd, {'device': os.fstat(mount_fd).st_dev, 'inode': os.fstat(mount_fd).st_ino})
                identities = {
                    'mount': {'device': os.fstat(mount_fd).st_dev, 'inode': os.fstat(mount_fd).st_ino},
                    'namespace': namespace,
                }
                try:
                    capacity_patch = (mock.patch.object(
                        apfs_pressure.volume, 'capacity_fd',
                        side_effect=CustodyError('unknown raw capacity')) if capacity == 'unknown'
                        else mock.patch.object(apfs_pressure.volume, 'capacity_fd', return_value={
                            'available': apfs_volume.LOW, 'total': apfs_volume.IMAGE,
                            'block_size': 4096}))
                    with capacity_patch, \
                         mock.patch.object(apfs_pressure.volume, 'create') as create:
                        expected = ('unknown raw capacity' if capacity == 'unknown'
                                    else 'unexpected initial low pressure capacity')
                        with self.assertRaisesRegex(CustodyError, expected):
                            apfs_pressure.allocate(
                                'filler', apfs_volume.FILLER_REQUESTS, mount_fd, namespace_fd,
                                identities, Budget(), lambda *_args, **_kwargs: None, lambda: {},
                                stop_at_low=True)
                    create.assert_not_called()
                finally:
                    os.close(namespace_fd)
                    os.close(mount_fd)

    def test_unknown_capacity_after_a_write_stops_without_a_second_request(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            mount_fd = os.open(root, os.O_RDONLY | os.O_DIRECTORY)
            namespace_fd, namespace = apfs_volume.open_namespace(
                mount_fd, {'device': os.fstat(mount_fd).st_dev, 'inode': os.fstat(mount_fd).st_ino})
            identities = {
                'mount': {'device': os.fstat(mount_fd).st_dev, 'inode': os.fstat(mount_fd).st_ino},
                'namespace': namespace,
            }
            writes, events = [], []
            original_write = os.write

            def one_write(fd, data):
                writes.append(len(data))
                return original_write(fd, data)

            try:
                with mock.patch.object(apfs_pressure.os, 'write', side_effect=one_write), \
                     mock.patch.object(apfs_pressure.volume, 'capacity_fd',
                                       side_effect=CustodyError('unknown raw capacity')):
                    with self.assertRaisesRegex(CustodyError, 'unknown raw capacity'):
                        apfs_pressure.allocate(
                            'filler', apfs_volume.FILLER_REQUESTS, mount_fd, namespace_fd,
                            identities, Budget(),
                            lambda event, **fields: events.append((event, fields)), lambda: {},
                            stop_at_low=True,
                            initial_capacity={'available': apfs_volume.SWITCH + 4096,
                                              'total': apfs_volume.IMAGE, 'block_size': 4096})
            finally:
                os.close(namespace_fd)
                os.close(mount_fd)
            self.assertEqual(writes, [apfs_volume.CHUNK])
            self.assertEqual(sum(event == 'close-result' for event, _ in events), 1)
            self.assertNotIn('settled-allocation', [event for event, _ in events])

    def test_fine_request_enospc_is_terminal_and_included_in_requested_total(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            mount_fd = os.open(root, os.O_RDONLY | os.O_DIRECTORY)
            namespace_fd, namespace = apfs_volume.open_namespace(
                mount_fd, {'device': os.fstat(mount_fd).st_dev, 'inode': os.fstat(mount_fd).st_ino})
            identities = {
                'mount': {'device': os.fstat(mount_fd).st_dev, 'inode': os.fstat(mount_fd).st_ino},
                'namespace': namespace,
            }
            calls, events = [], []

            def no_space(_fd, data):
                calls.append(len(data))
                raise OSError(errno.ENOSPC, 'fine write full')

            try:
                with mock.patch.object(apfs_pressure.os, 'write', side_effect=no_space):
                    result = apfs_pressure.allocate(
                        'filler', apfs_volume.FILLER_REQUESTS, mount_fd, namespace_fd, identities,
                        Budget(), lambda event, **fields: events.append((event, fields)), lambda: {},
                        stop_at_low=True,
                        initial_capacity={'available': apfs_volume.SWITCH,
                                          'total': apfs_volume.IMAGE, 'block_size': 4096})
            finally:
                os.close(namespace_fd)
                os.close(mount_fd)
            self.assertEqual(calls, [apfs_volume.FINE_CHUNK])
            self.assertEqual(result['writes'], 1)
            self.assertEqual(result['requested_bytes'], apfs_volume.FINE_CHUNK)
            self.assertEqual(result['errors'][0]['errno'], errno.ENOSPC)
            self.assertEqual(result['errors'][0]['stage'], 'write')
            self.assertEqual([event for event, _ in events].count('write-intent'), 1)
            self.assertEqual([fields['requested'] for event, fields in events
                              if event == 'write-result'], [apfs_volume.FINE_CHUNK])



if __name__ == '__main__':
    unittest.main()
