"""Mocked execute orchestration requires the exact packet and settled volume custody."""
import hashlib
import json
import tempfile
import unittest
from contextlib import ExitStack
from pathlib import Path
from unittest import mock

from d16_runtime import apfs_budget, apfs_packet, apfs_restore, apfs_supervisor, case
from d16_runtime import mounted, mounted_host, recovery_packet
from d16_runtime.policy import CustodyError


class _Budget:
    overall = 1000

    def __init__(self):
        self.phase, self.phases = None, {}

    def enter(self, phase):
        self.phase = phase
        self.phases[phase] = 900 if phase == 'setup' else 800

    def check(self, *, overall_only=False):
        return self.overall if overall_only else self.phases.get(self.phase, 900)

    def retire_preparation(self, journal):
        journal('controller-preparation-retired', deadline=900)
        self.phase = None


class _Host:
    def __init__(self, failure=None):
        self.budget, self.events, self.children, self.failure = _Budget(), [], [], failure

    def journal(self, event, **values):
        self.events.append((event, values))
        if event == self.failure:
            raise OSError('injected host journal failure')

    def close(self):
        pass


class _Child:
    pid = 818

    def __init__(self, alive=False):
        self.alive = alive

    def poll(self):
        return None if self.alive else 0


class ApfsOrchestrationTests(unittest.TestCase):
    def _execute(self, temporary, *, monitor_failure=None, journal_failure=None,
                 verification_failure=None, preserved_worker=None, preserved_role='volume'):
        base = Path(temporary) / 'case'
        packet = {'source_commit': 'a' * 40}
        packet_bytes = json.dumps(packet, separators=(',', ':')).encode()
        digest = hashlib.sha256(packet_bytes).hexdigest()
        host = _Host(journal_failure)
        launches, monitored, verified = [], [], []
        pins = {name: {'path': '/scratch/' + name, 'sha256': 'b' * 64}
                for name in ('stub', 'executable')}
        report = dict(descriptors_closed=True, underlying={'device': 1, 'inode': 2},
                      mounted={'device': '/dev/disk2', 'volume_uuid': 'v',
                               'backing': {'device': 1, 'inode': 3},
                               'payload': {'device': 2, 'inode': 4}},
                      boot='boot', pids=[818], worker_pid=818, worker_session=818)

        def reserve(_packet):
            base.mkdir(mode=0o700)
            return base

        def launch(_base, role, selected, _overall, _config, *, registry, on_spawn, **_kwargs):
            launches.append((role, selected))
            child = _Child(alive=bool(monitor_failure or journal_failure))
            registry.append(child)
            on_spawn(child)
            return child, 100 + len(launches)

        def monitor(child, _control, role, _overall, journal, **_kwargs):
            monitored.append(role)
            if monitor_failure:
                raise CustodyError(monitor_failure)
            result = (preserved_worker if role == preserved_role and preserved_worker else
                      {'status': 'restored' if role == 'volume' else 'detached'})
            journal('worker-record', role=role, pid=child.pid, value={'event': 'final'})
            is_preserved = result.get('status') == 'preserved'
            journal('worker-wait', role=role, pid=child.pid,
                    actual_wait=1 if is_preserved else 0,
                    observed_exit=1 if is_preserved else 0,
                    error=None, no_signal=True, original_handle_retained=False)
            return {'event': 'final', 'result': result}

        def verify(_base, role, final):
            verified.append((role, final))
            if role == preserved_role and preserved_worker:
                raise apfs_supervisor.PreservedWorkerError(role, preserved_worker, [818, 819])
            if role == 'volume' and verification_failure:
                raise CustodyError(verification_failure)
            return report if role == 'volume' else None

        patches = (
            mock.patch.object(apfs_packet, 'reserve_case', side_effect=reserve),
            mock.patch.object(apfs_budget, 'Budget', side_effect=lambda: host.budget),
            mock.patch.object(apfs_budget, 'Commands', side_effect=lambda *_args, **_kwargs: host),
            mock.patch.object(apfs_supervisor, 'start'),
            mock.patch.object(apfs_supervisor, 'monitor', side_effect=monitor),
            mock.patch.object(apfs_supervisor, 'verify_final', side_effect=verify),
            mock.patch.object(mounted, '_copy_harness'),
            mock.patch.object(mounted_host, 'acl_clean'),
            mock.patch.object(case, 'pin'),
            mock.patch.object(recovery_packet, 'PYTHON_PINS', pins),
        )
        with ExitStack() as stack:
            for patcher in patches:
                stack.enter_context(patcher)
            result = apfs_restore.execute(packet, selected_sha256=digest,
                                          packet_bytes=packet_bytes, launcher=launch)
        return result, host, launches, monitored, verified, digest

    def test_success_waits_for_volume_receipt_before_settlement(self):
        with tempfile.TemporaryDirectory() as temporary:
            result, host, launches, monitored, verified, digest = self._execute(temporary)
        self.assertEqual(result['status'], 'pass')
        self.assertEqual(launches, [('volume', digest), ('settlement', digest)])
        self.assertEqual(monitored, ['volume', 'settlement'])
        self.assertEqual([role for role, _ in verified], ['volume', 'settlement'])
        events = [event for event, _ in host.events]
        self.assertLess(events.index('controller-preparation-retired'), events.index('worker-wait'))
        self.assertLess(events.index('worker-wait'),
                        events.index('worker-intent', events.index('controller-preparation-retired') + 1))
        selected = next(values for event, values in host.events if event == 'selected-packet')
        self.assertEqual(selected['exact_byte_sha256'], digest)

    def test_packet_digest_mismatch_stops_before_launcher(self):
        packet = {'source_commit': 'a' * 40}
        packet_bytes = json.dumps(packet, separators=(',', ':')).encode()
        launcher = mock.Mock()
        with self.assertRaisesRegex(CustodyError, 'selected APFS packet bytes differ'):
            apfs_restore.execute(packet, selected_sha256='0' * 64,
                                 packet_bytes=packet_bytes, launcher=launcher)
        launcher.assert_not_called()

    def test_volume_monitor_failure_never_starts_settlement(self):
        with tempfile.TemporaryDirectory() as temporary:
            result, _host, launches, monitored, _verified, _digest = self._execute(
                temporary, monitor_failure='wait unresolved')
        self.assertEqual(result['status'], 'preserved')
        self.assertEqual([role for role, _ in launches], ['volume'])
        self.assertEqual(monitored, ['volume'])

    def test_volume_spawn_journal_failure_never_starts_settlement(self):
        with tempfile.TemporaryDirectory() as temporary:
            result, _host, launches, monitored, _verified, _digest = self._execute(
                temporary, journal_failure='worker-spawn')
        self.assertEqual(result['status'], 'preserved')
        self.assertEqual([role for role, _ in launches], ['volume'])
        self.assertEqual(monitored, [])

    def test_volume_journal_verification_failure_never_starts_settlement(self):
        with tempfile.TemporaryDirectory() as temporary:
            result, _host, launches, monitored, verified, _digest = self._execute(
                temporary, verification_failure='volume journal incomplete')
        self.assertEqual(result['status'], 'preserved')
        self.assertEqual([role for role, _ in launches], ['volume'])
        self.assertEqual(monitored, ['volume'])
        self.assertEqual([role for role, _ in verified], ['volume'])

    def test_verified_preserved_worker_reason_never_starts_settlement(self):
        worker_result = dict(status='preserved', role='volume',
                             error='pressure acceptance not proved')
        with tempfile.TemporaryDirectory() as temporary:
            result, host, launches, monitored, verified, _digest = self._execute(
                temporary, preserved_worker=worker_result)
        self.assertEqual(result['status'], 'preserved')
        self.assertEqual(result['verified_worker_reason'], {
            'role': 'volume', 'result': worker_result, 'unresolved_pids': [818, 819]})
        self.assertEqual([role for role, _ in launches], ['volume'])
        self.assertEqual(monitored, ['volume'])
        self.assertEqual([role for role, _ in verified], ['volume'])
        self.assertFalse(any(event == 'worker-intent' and values.get('role') == 'settlement'
                             for event, values in host.events))

    def test_settlement_preserved_result_stays_distinct_from_volume_success(self):
        worker_result = dict(status='preserved', role='settlement',
                             error='detach evidence incomplete')
        with tempfile.TemporaryDirectory() as temporary:
            result, _host, launches, monitored, verified, _digest = self._execute(
                temporary, preserved_worker=worker_result, preserved_role='settlement')
        self.assertEqual(result['status'], 'preserved')
        self.assertEqual(result['verified_worker_reason'], {
            'role': 'settlement', 'result': worker_result, 'unresolved_pids': [818, 819]})
        self.assertEqual([role for role, _ in launches], ['volume', 'settlement'])
        self.assertEqual(monitored, ['volume', 'settlement'])
        self.assertEqual([role for role, _ in verified], ['volume', 'settlement'])


if __name__ == '__main__':
    unittest.main()
