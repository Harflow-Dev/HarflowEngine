"""APFS pressure request, byte, and host cadence bounds."""
import unittest
from unittest import mock

from d16_runtime import apfs_pressure, apfs_volume
from d16_runtime.apfs_budget import Budget
from d16_runtime.policy import CustodyError


class ApfsPressureBoundsTests(unittest.TestCase):
    def test_exact_write_witness_and_independent_capacity_drop_admit_restoration(self):
        initial = {'available': 600 * apfs_volume.MIB, 'total': apfs_volume.IMAGE,
                   'block_size': 4096}
        before = {'available': 64 * apfs_volume.MIB, 'total': apfs_volume.IMAGE,
                  'block_size': 4096}
        settled = {'available': before['available'] - 4096, 'total': apfs_volume.IMAGE,
                   'block_size': 4096}
        samples = iter((initial, before, settled))
        reserve = dict(identity={'allocated': apfs_volume.RESERVE}, errors=[], closed=True,
                       actual=apfs_volume.RESERVE, writes=apfs_volume.RESERVE_REQUESTS,
                       requested_bytes=apfs_volume.RESERVE)
        identity = {'device': 7, 'inode': 9, 'uid': 503, 'links': 1,
                    'size': apfs_volume.CHUNK, 'allocated': apfs_volume.CHUNK}
        witness = dict(index=1, requested=apfs_volume.FINE_CHUNK, descriptor=13,
                       before=dict(identity), after=dict(identity), errno=28,
                       pattern_sha256='a' * 64)
        filler = dict(identity=dict(identity), errors=[{'stage': 'write', 'errno': 28}],
                      closed=True, actual=apfs_volume.CHUNK, writes=2,
                      requested_bytes=apfs_volume.CHUNK + apfs_volume.FINE_CHUNK,
                      witness=witness)
        events = []

        def sample(_mount, _namespace, _identities, journal, event, **fields):
            value = next(samples)
            journal(event, **fields, **value)
            return value

        gain = {'available': settled['available'] + apfs_volume.GAIN}
        final = {'available': apfs_volume.RECOVERED}
        with mock.patch.object(apfs_pressure, 'sample', side_effect=sample), \
             mock.patch.object(apfs_pressure, 'allocate', side_effect=(reserve, filler)), \
             mock.patch.object(apfs_pressure, '_checkpoint'), \
             mock.patch.object(apfs_pressure.volume, 'entry'), \
             mock.patch.object(apfs_pressure.volume, 'absent', return_value=True), \
             mock.patch.object(apfs_pressure, 'remove') as remove, \
             mock.patch.object(apfs_pressure, 'recovered', side_effect=(gain, final)):
            result = apfs_pressure.exercise(
                10, 11, {'mount': {'device': 7}, 'namespace': {}}, Budget(),
                lambda event, **fields: events.append((event, fields)),
                lambda: {'available': apfs_volume.HOST_FLOOR}, lambda: None)

        self.assertEqual(result['status'], 'restored')
        self.assertEqual([call.args[0] for call in remove.call_args_list], ['reserve', 'filler'])
        admitted = [fields for event, fields in events if event == 'pressure-admitted']
        self.assertEqual(len(admitted), 1)
        self.assertEqual(admitted[0], {
            'before_available': before['available'],
            'settled_available': settled['available'],
            'available_drop': before['available'] - settled['available'],
            'filler_allocated': identity['allocated'],
            'witness': witness,
        })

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
        identity = {'allocated': apfs_volume.CHUNK}
        witness = dict(index=0, requested=apfs_volume.CHUNK, descriptor=12,
                       before={'size': apfs_volume.CHUNK}, after={'size': apfs_volume.CHUNK},
                       errno=28, pattern_sha256='b' * 64)
        filler = dict(identity=identity, errors=[{'stage': 'write', 'errno': 28}], closed=True,
                      actual=apfs_volume.CHUNK, writes=1, requested_bytes=apfs_volume.CHUNK,
                      witness=witness)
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

    def test_pressure_requires_a_filler_write_enospc_witness(self):
        for failure in ('no-witness', 'capacity-only', 'reserve-enospc', 'flush-enospc'):
            with self.subTest(failure=failure):
                before = {'available': 64 * apfs_volume.MIB, 'total': apfs_volume.IMAGE,
                          'block_size': 4096}
                samples = iter(({'available': 600 * apfs_volume.MIB}, before,
                                {'available': before['available'] - 4096}))
                reserve = dict(identity={'allocated': apfs_volume.RESERVE}, errors=[], closed=True,
                               actual=apfs_volume.RESERVE, writes=apfs_volume.RESERVE_REQUESTS,
                               requested_bytes=apfs_volume.RESERVE)
                filler = dict(identity={'allocated': apfs_volume.CHUNK}, closed=True, actual=apfs_volume.CHUNK,
                              writes=2, requested_bytes=apfs_volume.CHUNK + apfs_volume.FINE_CHUNK,
                              witness={'index': 1, 'requested': apfs_volume.FINE_CHUNK, 'errno': 28})
                if failure == 'no-witness':
                    filler['witness'] = None
                    filler['errors'] = [{'stage': 'write', 'errno': 28}]
                elif failure == 'capacity-only':
                    filler['errors'] = []
                elif failure == 'reserve-enospc':
                    reserve['errors'] = [{'stage': 'write', 'errno': 28}]
                    filler['errors'] = [{'stage': 'write', 'errno': 28}]
                else:
                    filler['errors'] = [{'stage': 'flush', 'errno': 28}]
                events = []
                with mock.patch.object(apfs_pressure, 'sample', side_effect=lambda *_a, **_k: next(samples)), \
                     mock.patch.object(apfs_pressure, 'allocate', side_effect=(reserve, filler)), \
                     mock.patch.object(apfs_pressure, '_checkpoint'), \
                     mock.patch.object(apfs_pressure.volume, 'entry'), \
                     mock.patch.object(apfs_pressure, 'remove') as remove:
                    expected = ('reserve allocation/flush/close proof failed'
                                if failure == 'reserve-enospc' else 'pressure acceptance not proved')
                    with self.assertRaisesRegex(CustodyError, expected):
                        apfs_pressure.exercise(
                            10, 11, {'mount': {'device': 7}, 'namespace': {}}, Budget(),
                            lambda event, **fields: events.append((event, fields)),
                            lambda: {'available': 2 * apfs_volume.IMAGE}, lambda: None)
                self.assertFalse(any(event == 'pressure-admitted' for event, _ in events))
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
                registered = {'device': 7, 'inode': 99, 'uid': 503, 'links': 1,
                              'size': 0, 'allocated': 0}
                with mock.patch.object(apfs_pressure.volume, 'create', return_value=(99, registered)), \
                     mock.patch.object(apfs_pressure.volume, 'namespace_checkpoint', return_value=({}, {})), \
                     mock.patch.object(apfs_pressure.volume, 'entry'), \
                     mock.patch.object(apfs_pressure.volume, 'descriptor_entry',
                                       side_effect=lambda _fd, _namespace, _name, _device, expected, size:
                                       dict(expected, size=size, allocated=size)), \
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
        registered = {'device': 7, 'inode': 99, 'uid': 503, 'links': 1,
                      'size': 0, 'allocated': 0}
        with mock.patch.object(apfs_volume, 'FILLER_REQUESTS', 33), \
             mock.patch.object(apfs_pressure.volume, 'create', return_value=(99, registered)), \
             mock.patch.object(apfs_pressure.volume, 'namespace_checkpoint', return_value=({}, {})), \
             mock.patch.object(apfs_pressure.volume, 'entry',
                               side_effect=lambda *_a, **_k: dict(
                                   registered, size=sum(written), allocated=sum(written))), \
             mock.patch.object(apfs_pressure.volume, 'descriptor_entry',
                               side_effect=lambda _fd, _namespace, _name, _device, expected, size:
                               dict(expected, size=size, allocated=size)), \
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
                      requested_bytes=apfs_volume.MAX_REQUESTED_BYTES - apfs_volume.RESERVE,
                      witness=None)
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
