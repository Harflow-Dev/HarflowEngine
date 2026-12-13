"""Pressure writes stop on short writes or ENOSPC and close once."""
import errno
import hashlib
import os
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

from d16_runtime import apfs_pressure, apfs_volume
from d16_runtime.apfs_budget import Budget
from d16_runtime.policy import CustodyError

import d16_owner


def setUpModule():
    d16_owner.use_current_owner()


class ApfsPressureTests(unittest.TestCase):

    def _exercise_exact_enospc_with_followup_failure(self, failure):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            mount_fd = os.open(root, os.O_RDONLY | os.O_DIRECTORY)
            mount_identity = {'device': os.fstat(mount_fd).st_dev, 'inode': os.fstat(mount_fd).st_ino}
            namespace_fd, namespace = apfs_volume.open_namespace(mount_fd, mount_identity)
            identities = {'mount': mount_identity, 'namespace': namespace}
            original_write, original_fsync, original_close = os.write, os.fsync, os.close
            original_descriptor_entry = apfs_volume.descriptor_entry
            original_allocate = apfs_pressure.allocate
            writes, events, removes = [], [], []
            now = [0]
            samples = iter((
                {'available': 600 * apfs_volume.MIB, 'total': apfs_volume.IMAGE, 'block_size': 4096},
                {'available': apfs_volume.SWITCH + 4096, 'total': apfs_volume.IMAGE, 'block_size': 4096},
                {'available': apfs_volume.SWITCH, 'total': apfs_volume.IMAGE, 'block_size': 4096},
                {'available': apfs_volume.SWITCH - 4096, 'total': apfs_volume.IMAGE, 'block_size': 4096},
            ))
            reserve = dict(identity={'allocated': apfs_volume.RESERVE}, errors=[], closed=True,
                           actual=apfs_volume.RESERVE, writes=apfs_volume.RESERVE_REQUESTS,
                           requested_bytes=apfs_volume.RESERVE)
            budget = (Budget(clock=lambda: now[0], overall=100, phases={'pressure': 5})
                      if failure == 'deadline' else Budget())

            def write(fd, data):
                writes.append(len(data))
                if len(writes) == 1:
                    return original_write(fd, data)
                if failure == 'deadline':
                    now[0] = 5
                raise OSError(errno.ENOSPC, 'exact filler write full')

            close_calls = []

            def close(fd):
                close_calls.append(fd)
                original_close(fd)
                if failure == 'close':
                    raise OSError(errno.EIO, 'close outcome uncertain')

            descriptor_calls = []
            drift_recorded = [False]

            def descriptor_entry(*args, **kwargs):
                value = original_descriptor_entry(*args, **kwargs)
                # The first bookend after the second write is the post-ENOSPC
                # snapshot; later bookends settle the completed allocation.
                mutate = (failure == 'allocation-drift' and len(writes) == 2
                          and not drift_recorded[0])
                result = dict(value, allocated=value['allocated'] + 4096) if mutate else value
                descriptor_calls.append(dict(result, write_count=len(writes), mutated=mutate))
                drift_recorded[0] = drift_recorded[0] or mutate
                return result

            def allocate(name, count, *args, **kwargs):
                if name == 'reserve':
                    return reserve
                return original_allocate(name, count, *args, **kwargs)

            with mock.patch.object(apfs_pressure, 'sample', side_effect=lambda *_a, **_k: next(samples)), \
                 mock.patch.object(apfs_pressure, 'allocate', side_effect=allocate), \
                 mock.patch.object(apfs_pressure.volume, 'descriptor_entry', side_effect=descriptor_entry), \
                 mock.patch.object(apfs_pressure.os, 'write', side_effect=write), \
                 mock.patch.object(apfs_pressure.os, 'fsync', side_effect=(
                     OSError(errno.EIO, 'flush failed') if failure == 'fsync' else None)), \
                 mock.patch.object(apfs_pressure.os, 'close', side_effect=close), \
                 mock.patch.object(apfs_pressure, 'remove', side_effect=lambda *a, **k: removes.append(a[0])):
                expected = ('stop/immutable phase deadline; preserve' if failure == 'deadline'
                            else 'pressure acceptance not proved')
                with self.assertRaisesRegex(CustodyError, expected):
                    apfs_pressure.exercise(
                        mount_fd, namespace_fd, identities, budget,
                        lambda event, **fields: events.append((event, fields)),
                        lambda: {'available': apfs_volume.HOST_FLOOR}, lambda: None)
            try:
                os.unlink('filler', dir_fd=namespace_fd)
            except FileNotFoundError:
                pass
            finally:
                original_close(namespace_fd)
                original_close(mount_fd)
            return writes, events, removes, close_calls, descriptor_calls

    def test_exact_enospc_with_flush_or_close_failure_never_admits_or_unlinks(self):
        for failure in ('fsync', 'close'):
            with self.subTest(failure=failure):
                writes, events, removes, close_calls, _descriptors = \
                    self._exercise_exact_enospc_with_followup_failure(failure)
                self.assertEqual(writes, [apfs_volume.CHUNK, apfs_volume.FINE_CHUNK])
                self.assertEqual(len(close_calls), 1)
                self.assertTrue(any(event == 'filler-write-enospc' for event, _ in events))
                self.assertFalse(any(event == 'pressure-admitted' for event, _ in events))
                self.assertEqual(removes, [])

    def test_allocation_drift_after_exact_enospc_suppresses_witness_and_admission(self):
        writes, events, removes, _close_calls, descriptors = \
            self._exercise_exact_enospc_with_followup_failure('allocation-drift')
        self.assertEqual(writes, [apfs_volume.CHUNK, apfs_volume.FINE_CHUNK])
        before = [value for value in descriptors if value['write_count'] == 1][-1]
        after = next(value for value in descriptors if value['mutated'])
        self.assertEqual(before['size'], after['size'])
        self.assertNotEqual(before['allocated'], after['allocated'])
        self.assertFalse(any(event == 'filler-write-enospc' for event, _ in events))
        self.assertFalse(any(event == 'pressure-admitted' for event, _ in events))
        self.assertEqual(removes, [])

    def test_deadline_crossing_exact_enospc_boundary_suppresses_witness(self):
        writes, events, removes, close_calls, _descriptors = \
            self._exercise_exact_enospc_with_followup_failure('deadline')
        self.assertEqual(writes, [apfs_volume.CHUNK, apfs_volume.FINE_CHUNK])
        self.assertEqual(len(close_calls), 1)
        self.assertTrue(any(event == 'write-result' and fields.get('errno') == errno.ENOSPC
                            for event, fields in events))
        self.assertFalse(any(event == 'filler-write-enospc' for event, _ in events))
        self.assertFalse(any(event == 'pressure-admitted' for event, _ in events))
        self.assertEqual(removes, [])

    def test_exact_nonempty_filler_write_enospc_records_descriptor_witness(self):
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
            original_write = os.write

            def one_success_then_enospc(fd, data):
                calls.append((fd, len(data)))
                if len(calls) == 1:
                    return original_write(fd, data)
                raise OSError(errno.ENOSPC, 'filler volume full')

            try:
                with mock.patch.object(apfs_pressure.os, 'write', side_effect=one_success_then_enospc), \
                     mock.patch.object(apfs_pressure.volume, 'capacity_fd', return_value={
                         'available': apfs_volume.SWITCH, 'total': apfs_volume.IMAGE,
                         'block_size': 4096}):
                    result = apfs_pressure.allocate(
                        'filler', apfs_volume.FILLER_REQUESTS, mount_fd, namespace_fd,
                        identities, Budget(),
                        lambda event, **fields: events.append((event, fields)), lambda: {},
                        stop_at_low=True,
                        initial_capacity={'available': apfs_volume.SWITCH + 4096,
                                          'total': apfs_volume.IMAGE, 'block_size': 4096})
            finally:
                os.close(namespace_fd)
                os.close(mount_fd)

            witness = result['witness']
            intents = [fields for event, fields in events if event == 'write-intent']
            outcomes = [fields for event, fields in events if event == 'write-result']
            self.assertEqual([size for _fd, size in calls],
                             [apfs_volume.CHUNK, apfs_volume.FINE_CHUNK])
            self.assertEqual(result['actual'], apfs_volume.CHUNK)
            self.assertEqual(result['errors'], [{'stage': 'write', 'errno': errno.ENOSPC,
                                                  'error': '[Errno 28] filler volume full'}])
            self.assertTrue(result['closed'])
            self.assertGreaterEqual(result['identity']['allocated'], result['actual'])
            self.assertEqual(witness['errno'], errno.ENOSPC)
            self.assertEqual(witness['index'], 1)
            self.assertEqual(witness['requested'], apfs_volume.FINE_CHUNK)
            self.assertEqual(witness['descriptor'], calls[0][0])
            self.assertEqual(witness['before'], witness['after'])
            self.assertEqual(witness['before']['size'], apfs_volume.CHUNK)
            self.assertEqual(witness['after'], result['identity'])
            self.assertEqual(witness['pattern_sha256'], hashlib.sha256(
                apfs_pressure.PATTERN[:apfs_volume.FINE_CHUNK]).hexdigest())
            self.assertEqual([entry['requested'] for entry in intents],
                             [apfs_volume.CHUNK, apfs_volume.FINE_CHUNK])
            self.assertEqual([entry['requested'] for entry in outcomes],
                             [apfs_volume.CHUNK, apfs_volume.FINE_CHUNK])
            self.assertEqual(outcomes[-1]['errno'], errno.ENOSPC)
            self.assertIsNone(outcomes[-1]['actual'])
            self.assertTrue(any(event == 'filler-write-enospc' and fields == witness
                                for event, fields in events))
            self.assertTrue(any(event == 'allocation-before-close' and fields['identity'] == witness['after']
                                for event, fields in events))
            self.assertTrue(any(event == 'close-result' and fields['success'] for event, fields in events))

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
                      requested_bytes=apfs_volume.IMAGE - apfs_volume.RESERVE,
                      witness={'index': 991, 'requested': apfs_volume.FINE_CHUNK,
                               'descriptor': 13, 'before': {'size': apfs_volume.IMAGE},
                               'after': {'size': apfs_volume.IMAGE}, 'errno': errno.ENOSPC,
                               'pattern_sha256': 'c' * 64})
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
