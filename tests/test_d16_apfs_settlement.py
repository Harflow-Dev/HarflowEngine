"""Settlement census scopes holders and preserves worker session custody."""
import errno
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

from d16_runtime import apfs_host, apfs_settlement
from d16_runtime.policy import CustodyError


class _Host:
    def __init__(self, rows, holder=None):
        self.rows, self.holder = rows, holder or {'stdout': b'', 'stderr': b'', 'code': 1}
        self.calls, self.events = [], []
        self.budget = SimpleNamespace(check=lambda **_kwargs: 900)

    def run(self, argv, timeout, **kwargs):
        self.calls.append((argv, timeout, kwargs))
        if argv[0] == '/usr/sbin/sysctl':
            return {'stdout': b'boot-uuid', 'stderr': b'', 'code': 0}
        if argv[0] == '/bin/ps':
            return {'stdout': self.rows, 'stderr': b'', 'code': 0}
        return self.holder

    def journal(self, event, **values):
        self.events.append((event, values))


def _custody(**overrides):
    value = dict(boot='boot-uuid', worker_pid=818, worker_session=818, pids=[818, 819])
    return dict(value, **overrides)


class ApfsSettlementTests(unittest.TestCase):
    def test_holder_queries_exclude_backing_image_and_host_journal(self):
        with tempfile.TemporaryDirectory() as temporary:
            base = Path(temporary)
            host = _Host(b'0 0 0\n901 1 902\n')
            with mock.patch.object(apfs_settlement.os, 'getsid', return_value=0) as getsid:
                apfs_settlement.census(host, base, _custody())
            getsid.assert_called_once_with(901)
        holder_calls = [argv for argv, _, _ in host.calls if argv[0] == '/usr/sbin/lsof']
        mount = str(base / 'mount-root')
        self.assertEqual(holder_calls, [
            ['/usr/sbin/lsof', '-t', '+D', mount],
            ['/usr/sbin/lsof', '-t', '+f', '--', str(Path(mount) / 'payload')],
        ])
        self.assertTrue(all('restoration.dmg' not in str(argv) for argv in holder_calls))
        self.assertTrue(all('mounted-commands.jsonl' not in str(argv) for argv in holder_calls))
        receipt = next(values for event, values in host.events if event == 'same-boot-pid-session-absence')
        self.assertEqual(receipt['kernel_sentinel_count'], 1)

    def test_reused_prior_pid_refuses_before_holder_queries(self):
        with tempfile.TemporaryDirectory() as temporary:
            host = _Host(b'818 1 818\n')
            with self.assertRaisesRegex(CustodyError, 'present or reused'):
                apfs_settlement.census(host, Path(temporary), _custody())
        self.assertEqual(len(host.calls), 2)

    def test_same_worker_session_refuses_even_with_other_parent_and_group(self):
        with tempfile.TemporaryDirectory() as temporary:
            host = _Host(b'901 1 902\n')
            with mock.patch.object(apfs_settlement.os, 'getsid', return_value=818):
                with self.assertRaisesRegex(CustodyError, 'session candidate remains'):
                    apfs_settlement.census(host, Path(temporary), _custody())
        self.assertEqual(len(host.calls), 2)

    def test_vanished_row_is_recorded_but_non_esrch_lookup_is_unknown(self):
        with tempfile.TemporaryDirectory() as temporary:
            base = Path(temporary)
            host = _Host(b'901 1 902\n')
            with mock.patch.object(apfs_settlement.os, 'getsid',
                                   side_effect=ProcessLookupError(errno.ESRCH, 'vanished')):
                apfs_settlement.census(host, base, _custody())
            receipt = next(values for event, values in host.events if event == 'same-boot-pid-session-absence')
            self.assertEqual(receipt['vanished_unassociated'], 1)
            unknown = _Host(b'901 1 902\n')
            with mock.patch.object(apfs_settlement.os, 'getsid', side_effect=OSError(errno.EPERM, 'denied')):
                with self.assertRaisesRegex(CustodyError, 'session lookup unknown'):
                    apfs_settlement.census(unknown, base, _custody())
            self.assertEqual(len(unknown.calls), 2)

    def test_kernel_sentinel_must_be_exact_unique_and_accompanied_by_processes(self):
        for rows, message in ((b'0 1 0\n901 1 902\n', 'malformed kernel sentinel'),
                              (b'0 0 0\n0 0 0\n901 1 902\n', 'duplicate PID'),
                              (b'0 0 0\n', 'lacks non-kernel')):
            with self.subTest(rows=rows), tempfile.TemporaryDirectory() as temporary:
                host = _Host(rows)
                with self.assertRaisesRegex(CustodyError, message):
                    apfs_settlement.census(host, Path(temporary), _custody())

    def test_holder_warning_prevents_detach(self):
        with tempfile.TemporaryDirectory() as temporary:
            base = Path(temporary)
            warning = _Host(b'901 1 902\n', {'stdout': b'', 'stderr': b'lsof warning', 'code': 1})
            with mock.patch.object(apfs_settlement, 'attest'), \
                 mock.patch.object(apfs_settlement, 'detach') as detach, \
                 mock.patch.object(apfs_settlement.os, 'getsid', return_value=999):
                with self.assertRaisesRegex(CustodyError, 'holders visible/unknown'):
                    apfs_settlement.settle(warning, base, {
                        'mounted': {}, 'underlying': {}, 'custody': _custody()})
            detach.assert_not_called()

    def test_final_capacity_shortfall_prevents_detach_command(self):
        with tempfile.TemporaryDirectory() as temporary:
            host = _Host(b'')
            expected = {'device': '/dev/disk2'}
            low = {'capacity': {'available': 512 * 1024 ** 2 - 1}}
            with mock.patch.object(apfs_host, 'attest', return_value=low):
                with self.assertRaisesRegex(CustodyError, 'final capacity below 512 MiB'):
                    apfs_host.detach(host, Path(temporary), {}, expected)
            self.assertEqual(host.calls, [])


if __name__ == '__main__':
    unittest.main()
