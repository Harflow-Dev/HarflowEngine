"""APFS pressure request, byte, and host cadence bounds."""
import unittest
from unittest import mock

from d16_runtime import apfs_pressure, apfs_volume
from d16_runtime.apfs_budget import Budget
from d16_runtime.policy import CustodyError


class ApfsPressureBoundsTests(unittest.TestCase):
    def test_exercise_passes_the_exact_before_pressure_sample_to_filler(self):
        initial = {'available': 600 * apfs_volume.MIB, 'total': apfs_volume.IMAGE,
                   'block_size': 4096}
        before = {'available': apfs_volume.SWITCH + 123, 'total': apfs_volume.IMAGE,
                  'block_size': 4096}
        low = {'available': apfs_volume.SWITCH + 123, 'total': apfs_volume.IMAGE,
               'block_size': 4096}
        samples = iter((initial, before, low))
        reserve = dict(identity={'allocated': apfs_volume.RESERVE}, errors=[], closed=True,
                       actual=apfs_volume.RESERVE, writes=apfs_volume.RESERVE_REQUESTS,
                       requested_bytes=apfs_volume.RESERVE)
        filler = dict(identity={'allocated': 123}, errors=[], closed=True, actual=123,
                      writes=1, requested_bytes=apfs_volume.CHUNK)
        received = {}

        def allocate(name, *_args, **kwargs):
            if name == 'filler':
                received['sample'] = kwargs['initial_capacity']
                return filler
            return reserve

        with mock.patch.object(apfs_pressure, 'sample', side_effect=lambda *_a, **_k: next(samples)), \
             mock.patch.object(apfs_pressure, 'allocate', side_effect=allocate), \
             mock.patch.object(apfs_pressure, '_checkpoint'), \
             mock.patch.object(apfs_pressure.volume, 'entry'), \
             mock.patch.object(apfs_pressure, 'remove') as remove:
            with self.assertRaisesRegex(CustodyError, 'pressure acceptance not proved'):
                apfs_pressure.exercise(10, 11, {'mount': {'device': 7}, 'namespace': {}}, Budget(),
                                       lambda *_a, **_k: None,
                                       lambda: {'available': 2 * apfs_volume.IMAGE}, lambda: None)
        self.assertIs(received['sample'], before)
        remove.assert_not_called()

    def test_attempt_and_requested_byte_caps_stop_before_an_extra_write(self):
        for cap in ('requests', 'bytes'):
            with self.subTest(cap=cap):
                written = []
                events = []
                policies = [mock.patch.object(apfs_volume, 'FILLER_REQUESTS', 2)]
                if cap == 'requests':
                    policies.append(mock.patch.object(apfs_volume, 'MAX_REQUESTS',
                                                      apfs_volume.RESERVE_REQUESTS + 1))
                else:
                    policies.append(mock.patch.object(apfs_volume, 'MAX_REQUESTED_BYTES',
                                                      apfs_volume.RESERVE + apfs_volume.CHUNK))
                with mock.patch.object(apfs_pressure.volume, 'create', return_value=(99, {})), \
                     mock.patch.object(apfs_pressure.volume, 'namespace_checkpoint', return_value=({}, {})), \
                     mock.patch.object(apfs_pressure.volume, 'entry'), \
                     mock.patch.object(apfs_pressure, 'sample', return_value={
                         'available': apfs_volume.SWITCH + 1, 'total': apfs_volume.IMAGE,
                         'block_size': 4096}), \
                     mock.patch.object(apfs_pressure.os, 'write',
                                       side_effect=lambda _fd, data: written.append(len(data)) or len(data)), \
                     mock.patch.object(apfs_pressure.os, 'fsync'), \
                     mock.patch.object(apfs_pressure.os, 'close'), \
                     policies[0], policies[1]:
                    with self.assertRaisesRegex(CustodyError, 'combined allocation request cap'):
                        apfs_pressure.allocate(
                            'filler', 2, 10, 11, {'mount': {'device': 7}, 'namespace': {}},
                            Budget(), lambda event, **fields: events.append((event, fields)), lambda: {},
                            stop_at_low=True,
                            initial_capacity={'available': apfs_volume.SWITCH + 1,
                                              'total': apfs_volume.IMAGE, 'block_size': 4096})
                self.assertEqual(written, [apfs_volume.CHUNK])
                self.assertEqual(sum(event == 'write-intent' for event, _ in events), 1)

    def test_reserve_remains_thirty_two_coarse_requests(self):
        written, events = [], []
        with mock.patch.object(apfs_pressure.volume, 'create', return_value=(99, {})), \
             mock.patch.object(apfs_pressure.volume, 'namespace_checkpoint', return_value=({}, {})), \
             mock.patch.object(apfs_pressure.volume, 'entry', return_value={'size': apfs_volume.RESERVE}), \
             mock.patch.object(apfs_pressure, 'sample', return_value={
                 'available': 600 * apfs_volume.MIB, 'total': apfs_volume.IMAGE,
                 'block_size': 4096}), \
             mock.patch.object(apfs_pressure.os, 'write',
                               side_effect=lambda _fd, data: written.append(len(data)) or len(data)), \
             mock.patch.object(apfs_pressure.os, 'fsync'), \
             mock.patch.object(apfs_pressure.os, 'close'):
            result = apfs_pressure.allocate(
                'reserve', apfs_volume.RESERVE_REQUESTS, 10, 11,
                {'mount': {'device': 7}, 'namespace': {}}, Budget(),
                lambda event, **fields: events.append((event, fields)), lambda: {})
        self.assertEqual(written, [apfs_volume.CHUNK] * apfs_volume.RESERVE_REQUESTS)
        self.assertEqual(result['writes'], apfs_volume.RESERVE_REQUESTS)
        self.assertEqual(result['requested_bytes'], apfs_volume.RESERVE)
        self.assertFalse(any(event == 'pressure-size-switch' for event, _ in events))

    def test_host_capacity_is_checked_after_each_complete_thirty_two_filler_writes(self):
        written, events = [], []
        host_check = mock.Mock(return_value={'available': apfs_volume.HOST_FLOOR})
        with mock.patch.object(apfs_volume, 'FILLER_REQUESTS', 33), \
             mock.patch.object(apfs_pressure.volume, 'create', return_value=(99, {})), \
             mock.patch.object(apfs_pressure.volume, 'namespace_checkpoint', return_value=({}, {})), \
             mock.patch.object(apfs_pressure.volume, 'entry',
                               side_effect=lambda *_a, **_k: {'size': sum(written)}), \
             mock.patch.object(apfs_pressure, 'sample', return_value={
                 'available': apfs_volume.SWITCH + 4096, 'total': apfs_volume.IMAGE,
                 'block_size': 4096}), \
             mock.patch.object(apfs_pressure.os, 'write',
                               side_effect=lambda _fd, data: written.append(len(data)) or len(data)), \
             mock.patch.object(apfs_pressure.os, 'fsync'), \
             mock.patch.object(apfs_pressure.os, 'close'):
            result = apfs_pressure.allocate(
                'filler', 33, 10, 11, {'mount': {'device': 7}, 'namespace': {}}, Budget(),
                lambda event, **fields: events.append((event, fields)), host_check,
                stop_at_low=True,
                initial_capacity={'available': apfs_volume.SWITCH + 4096,
                                  'total': apfs_volume.IMAGE, 'block_size': 4096})
        self.assertEqual(result['writes'], 33)
        self.assertEqual(host_check.call_count, 1)
        checks = [fields for event, fields in events
                  if event == 'host-capacity' and fields.get('stage') == 'pressure-32']
        self.assertEqual(checks, [{'stage': 'pressure-32', 'available': apfs_volume.HOST_FLOOR}])

    def test_exhausted_filler_attempts_above_low_gate_preserve_before_restoration(self):
        reserve = dict(identity={'allocated': apfs_volume.RESERVE}, errors=[], closed=True,
                       actual=apfs_volume.RESERVE, writes=apfs_volume.RESERVE_REQUESTS,
                       requested_bytes=apfs_volume.RESERVE)
        filler = dict(identity={'allocated': apfs_volume.IMAGE - apfs_volume.RESERVE},
                      errors=[], closed=True, actual=apfs_volume.IMAGE - apfs_volume.RESERVE,
                      writes=apfs_volume.FILLER_REQUESTS,
                      requested_bytes=apfs_volume.MAX_REQUESTED_BYTES - apfs_volume.RESERVE)
        samples = iter(({'available': 600 * apfs_volume.MIB},
                        {'available': apfs_volume.SWITCH + 4096},
                        {'available': apfs_volume.SWITCH + 4096}))
        budget = Budget()
        with mock.patch.object(apfs_pressure, 'sample', side_effect=lambda *_a, **_k: next(samples)), \
             mock.patch.object(apfs_pressure, 'allocate', side_effect=(reserve, filler)), \
             mock.patch.object(apfs_pressure, '_checkpoint'), \
             mock.patch.object(apfs_pressure.volume, 'entry'), \
             mock.patch.object(apfs_pressure, 'remove') as remove:
            with self.assertRaisesRegex(CustodyError, 'pressure acceptance not proved'):
                apfs_pressure.exercise(10, 11, {'mount': {'device': 7}, 'namespace': {}}, budget,
                                       lambda *_a, **_k: None,
                                       lambda: {'available': 2 * apfs_volume.IMAGE}, lambda: None)
        remove.assert_not_called()


if __name__ == '__main__':
    unittest.main()
