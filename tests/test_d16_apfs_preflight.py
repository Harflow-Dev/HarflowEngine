"""Session, boot and host-capacity admission precede any image effect."""
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from d16_runtime import apfs_host, apfs_worker
from d16_runtime.policy import CustodyError


class _Budget:
    def check(self, **_kwargs):
        return 900

    def enter(self, _phase):
        pass


class _Host:
    def __init__(self, boot=b'12345678-1234-1234-1234-123456789abc'):
        self.budget, self.boot, self.calls, self.events = _Budget(), boot, [], []
        self.info_scope = None

    def run(self, argv, timeout, **_kwargs):
        self.calls.append((argv, timeout))
        return {'stdout': self.boot, 'stderr': b'', 'code': 0}

    def journal(self, event, **values):
        self.events.append((event, values))


class ApfsPreflightTests(unittest.TestCase):
    def test_volume_worker_routes_through_the_pressure_exercise_entrypoint(self):
        with tempfile.TemporaryDirectory() as temporary:
            base = Path(temporary) / 'case'
            host = _Host()
            host.children = []
            mount_identity = {'device': 7, 'inode': 8}
            namespace_identity = {'device': 7, 'inode': 9}
            host_identity = {'device': 1, 'inode': 2}
            mounted = {'payload': mount_identity}
            with mock.patch.object(apfs_worker, 'acl_clean'), \
                 mock.patch.object(apfs_worker, 'worker_preflight', return_value={
                     'boot': host.boot.decode(), 'worker_pid': 900, 'worker_session': 900}), \
                 mock.patch.object(apfs_worker, 'create_mount', return_value=({}, mounted)), \
                 mock.patch.object(apfs_worker.os, 'open', side_effect=(10, 12)), \
                 mock.patch.object(apfs_worker.volume, 'directory'), \
                 mock.patch.object(apfs_worker.volume, 'open_namespace',
                                   return_value=(11, namespace_identity)), \
                 mock.patch.object(apfs_worker, 'identity', return_value=host_identity), \
                 mock.patch.object(apfs_worker, 'exercise', return_value={'status': 'restored'}) as exercise, \
                 mock.patch.object(apfs_worker.os, 'close'), \
                 mock.patch.object(apfs_worker.os, 'getpid', return_value=900):
                report = apfs_worker.volume_run(host, base)

            self.assertEqual(report['status'], 'restored')
            self.assertTrue(report['descriptors_closed'])
            self.assertEqual(exercise.call_args.args[:4], (
                10, 11, {'mount': mount_identity, 'namespace': namespace_identity}, host.budget))

    def test_boot_session_and_group_refusals_precede_create_mount(self):
        for refusal in ('boot', 'session', 'group'):
            with self.subTest(refusal=refusal), tempfile.TemporaryDirectory() as temporary:
                host = _Host(b'invalid' if refusal == 'boot' else
                             b'12345678-1234-1234-1234-123456789abc')
                pid = 900
                session = 901 if refusal == 'session' else pid
                group = 901 if refusal == 'group' else pid
                with mock.patch.object(apfs_worker, 'acl_clean'), \
                     mock.patch.object(apfs_worker, 'create_mount') as create_mount, \
                     mock.patch.object(apfs_worker.os, 'getpid', return_value=pid), \
                     mock.patch.object(apfs_worker.os, 'getsid', return_value=session), \
                     mock.patch.object(apfs_worker.os, 'getpgrp', return_value=group):
                    with self.assertRaises(CustodyError):
                        apfs_worker.volume_run(host, Path(temporary) / 'case')
                create_mount.assert_not_called()

    def test_host_capacity_refusal_precedes_hdiutil_create_or_attach(self):
        with tempfile.TemporaryDirectory() as temporary:
            base = Path(temporary)
            mount = base / 'mount-root' / 'payload'
            mount.mkdir(parents=True, mode=0o700)
            mount.chmod(0o700)
            host = _Host()
            with mock.patch.object(apfs_host, 'unused'), \
                 mock.patch.object(apfs_host, 'private_directory', return_value={'device': 1, 'inode': 2}), \
                 mock.patch.object(apfs_host, 'identity', return_value={'device': 1, 'inode': 3}), \
                 mock.patch.object(apfs_host, 'capacity_host', side_effect=CustodyError('host floor')):
                with self.assertRaisesRegex(CustodyError, 'host floor'):
                    apfs_host.create_mount(host, base)
            self.assertEqual(host.calls, [])


if __name__ == '__main__':
    unittest.main()
