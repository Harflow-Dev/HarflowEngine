"""Preserved APFS worker terminals retain their verified failure and custody."""
import hashlib
import json
import subprocess
import unittest
from contextlib import ExitStack
from unittest import mock

from d16_runtime import apfs_packet, apfs_supervisor, apfs_worker
from d16_runtime.policy import CustodyError


ARCHIVED = [
    (43905.013158291, b'{"event":"ready","role":"volume","pid":19243,"overall":44504.93336}\n'),
    (43905.013253875, b'{"event":"phase","role":"volume","phase":"setup","deadline":44144.933368541}\n'),
    (43906.626056208, b'{"event":"phase","role":"volume","phase":"pressure","deadline":43996.625989}\n'),
    (43907.398244666, b'{"event":"final","role":"volume","result":{"status":"preserved","role":"volume","error":"pressure acceptance not proved"},"journal_sha256":"3925de60a976bcc5b888a66b7be6a07d8cdc39c57e31cf78db50a7cdd374c859","journal_bytes":598731,"phase_deadlines":{"setup":44144.933368541,"pressure":43996.625989}}\n'),
]


def _phase_records(role, count):
    phases = ('setup', 'pressure', 'restoration') if role == 'volume' else ('settlement',)
    durations = {'setup': 240, 'pressure': 90, 'restoration': 30, 'settlement': 220}
    deadlines, records = {}, [dict(event='ready', role=role, pid=818, overall=500)]
    now = 1.0
    for index, phase in enumerate(phases[:count]):
        deadline = now + durations[phase] - .01
        deadlines[phase] = deadline
        records.append(dict(event='phase', role=role, phase=phase, deadline=deadline))
    records.append(dict(event='final', role=role,
                        result=dict(status='preserved', role=role, error='bounded failure'),
                        journal_sha256='a' * 64, journal_bytes=10,
                        phase_deadlines=deadlines))
    return records


class _Stream:
    def __init__(self, fd):
        self.fd = fd

    def fileno(self):
        return self.fd

    def close(self):
        pass


class _Selector:
    def __init__(self):
        self.keys = {}

    def register(self, stream, _events, index):
        self.keys[stream] = type('Key', (), {'fileobj': stream, 'data': index})()

    def get_map(self):
        return self.keys

    def select(self, _timeout):
        return [(key, 1) for key in list(self.keys.values())]

    def unregister(self, stream):
        self.keys.pop(stream)

    def close(self):
        pass


class _ExitedChild:
    pid = 818

    def __init__(self, exit_code=1, wait_error=None):
        self.stdout, self.stderr = _Stream(10), _Stream(11)
        self.exit_code, self.wait_error = exit_code, wait_error

    def poll(self):
        return self.exit_code

    def wait(self, timeout=None):
        if self.wait_error:
            raise self.wait_error
        return self.exit_code


def _monitor_records(records, *, role='volume', exit_code=1, clock=lambda: 1.0):
    stdout = b''.join(json.dumps(row, separators=(',', ':')).encode() + b'\n'
                      for row in records)
    chunks = {10: [stdout, b''], 11: [b'']}
    child, journal = _ExitedChild(exit_code=exit_code), []
    with mock.patch.object(apfs_supervisor.selectors, 'DefaultSelector', _Selector), \
         mock.patch.object(apfs_supervisor.os, 'set_blocking'), \
         mock.patch.object(apfs_supervisor.os, 'read', side_effect=lambda fd, _size: chunks[fd].pop(0)), \
         mock.patch.object(apfs_supervisor.os, 'close'):
        final = apfs_supervisor.monitor(
            child, 99, role, 500, lambda event, **data: journal.append((event, data)),
            clock=clock, phase_deadline=100)
    return final, journal


class PreservedResultTests(unittest.TestCase):
    def _run_worker(self, role, *, failure=None, fail_first_phase_emit=False):
        class FakeBudget:
            def __init__(self, *, overall, phases, stop, on_enter):
                self.overall, self.phases, self.on_enter = overall, dict(phases), on_enter

            def enter(self, phase):
                deadline = {'setup': 100.0, 'pressure': 90.0,
                            'restoration': 30.0, 'settlement': 220.0}[phase]
                self.phases[phase] = deadline
                self.on_enter(phase, deadline)

        class FakeHost:
            def __init__(self, budget):
                self.budget, self.events, self.closed = budget, [], False

            def journal(self, event, **fields):
                self.events.append((event, fields))

            def close(self):
                self.closed = True

        base = '/scratch/case'
        phase = 'setup' if role == 'volume' else 'settlement'
        frame = dict(base=base, role=role, overall=500,
                     config={phase + '_deadline': 100.0})
        output, host_box = [], []

        def emit(value):
            if fail_first_phase_emit and value['event'] == 'phase':
                raise OSError('synthetic first phase output failure')
            output.append(json.dumps(value, separators=(',', ':')).encode() + b'\n')

        def commands(_evidence, _env, *, budget):
            host = FakeHost(budget)
            host_box.append(host)
            return host

        def volume_run(host, _base):
            if failure:
                raise CustodyError(failure)
            for name in ('setup', 'pressure', 'restoration'):
                host.budget.enter(name)
            return {'status': 'restored'}

        patches = (
            mock.patch.object(apfs_worker, 'validate_start', return_value=frame),
            mock.patch.object(apfs_worker.time, 'monotonic', return_value=1.0),
            mock.patch.object(apfs_worker, 'stop_reader', return_value=lambda: False),
            mock.patch.object(apfs_worker, 'Budget', FakeBudget),
            mock.patch.object(apfs_worker, 'Commands', side_effect=commands),
            mock.patch.object(apfs_worker, 'emit', side_effect=emit),
            mock.patch.object(apfs_worker, 'read_bound', return_value=b'journal'),
            mock.patch.object(apfs_worker.Path, 'mkdir'),
            mock.patch.object(apfs_worker, 'volume_run', side_effect=volume_run),
            mock.patch.object(apfs_worker, 'acl_clean'),
            mock.patch('d16_runtime.apfs_settlement.settle', return_value={'status': 'detached'}),
        )
        with ExitStack() as stack:
            for patcher in patches:
                stack.enter_context(patcher)
            code = apfs_worker.run(9, 'a' * 64)
        return code, output, host_box[0]

    def test_worker_failure_after_ready_before_first_phase_is_preserved(self):
        code, output, host = self._run_worker('volume', failure='pre-phase failure')
        records = [json.loads(frame) for frame in output]
        self.assertEqual(code, 1)
        self.assertEqual([row['event'] for row in records], ['ready', 'final'])
        self.assertEqual(records[-1]['result'], {
            'status': 'preserved', 'role': 'volume', 'error': 'pre-phase failure'})
        self.assertEqual(records[-1]['phase_deadlines'], {})
        self.assertTrue(host.closed)

    def test_worker_failed_first_phase_emit_is_not_claimed_as_announced(self):
        code, output, host = self._run_worker('volume', fail_first_phase_emit=True)
        records = [json.loads(frame) for frame in output]
        self.assertEqual(code, 1)
        self.assertEqual([row['event'] for row in records], ['ready', 'final'])
        self.assertIn('synthetic first phase output failure', records[-1]['result']['error'])
        self.assertEqual(records[-1]['phase_deadlines'], {})
        self.assertTrue(any(event == 'worker-preserved' for event, _ in host.events))

    def test_worker_success_terminal_bytes_keep_the_prior_shape_for_both_roles(self):
        cases = (
            ('volume', {'setup': 100.0, 'pressure': 90.0, 'restoration': 30.0},
             {'status': 'restored'}),
            ('settlement', {'settlement': 220.0}, {'status': 'detached'}),
        )
        for role, phase_deadlines, result in cases:
            with self.subTest(role=role):
                code, output, _host = self._run_worker(role)
                expected = dict(event='final', role=role, result=result,
                                journal_sha256=hashlib.sha256(b'journal').hexdigest(),
                                journal_bytes=len(b'journal'),
                                phase_deadlines=phase_deadlines)
                self.assertEqual(output[-1],
                                 json.dumps(expected, separators=(',', ':')).encode() + b'\n')
                self.assertEqual(code, 0)

    def test_archived_four_frames_replay_without_inventing_a_wait(self):
        previous_deadline = 44504.93336
        records = []
        for timestamp, frame_bytes in ARCHIVED:
            value = json.loads(frame_bytes)
            records.append(value)
            previous_deadline = apfs_supervisor._record_deadline(
                records, 'volume', 19243, 44504.93336, previous_deadline, timestamp)
        self.assertEqual(previous_deadline, 43996.625989)
        self.assertEqual(records[-1]['result']['error'], 'pressure acceptance not proved')
        self.assertNotIn('actual_wait', records[-1])
        self.assertEqual([timestamp for timestamp, _ in ARCHIVED], [
            43905.013158291, 43905.013253875, 43906.626056208, 43907.398244666])
        self.assertTrue(all(frame.endswith(b'\n') for _, frame in ARCHIVED))

    def test_preserved_final_is_valid_after_each_announced_phase_for_both_roles(self):
        for role, phase_count in (('volume', 0), ('volume', 1), ('volume', 2),
                                  ('volume', 3), ('settlement', 0), ('settlement', 1)):
            with self.subTest(role=role, phase_count=phase_count):
                records = []
                for value in _phase_records(role, phase_count):
                    records.append(value)
                    deadline = apfs_supervisor._record_deadline(
                        records, role, 818, 500, 100, 1.0)
                self.assertEqual(records[-1]['event'], 'final')
                self.assertEqual(deadline, 100)

    def test_success_final_keeps_the_existing_complete_phase_contract_for_both_roles(self):
        expected = {'volume': ('restored', ('setup', 'pressure', 'restoration')),
                    'settlement': ('detached', ('settlement',))}
        for role, (status, phases) in expected.items():
            with self.subTest(role=role):
                records = [dict(event='ready', role=role, pid=818, overall=500)]
                announced = {}
                for index, phase in enumerate(phases):
                    deadline = float(20 + index * 3)
                    announced[phase] = deadline
                    records.append(dict(event='phase', role=role, phase=phase,
                                        deadline=deadline))
                final = dict(event='final', role=role, result={'status': status},
                             journal_sha256='a' * 64, journal_bytes=10,
                             phase_deadlines=announced)
                records.append(final)
                for index, value in enumerate(records):
                    apfs_supervisor._record_deadline(records[:index + 1], role,
                                                     818, 500, 100, 1.0)
                self.assertEqual(set(final), {'event', 'role', 'result', 'journal_sha256',
                                              'journal_bytes', 'phase_deadlines'})

    def test_monitor_accepts_preserved_result_only_after_synthetic_exit_one_wait(self):
        records = _phase_records('volume', 2)
        stdout = b''.join(json.dumps(row, separators=(',', ':')).encode() + b'\n'
                          for row in records)
        chunks = {10: [stdout, b''], 11: [b'']}
        child = _ExitedChild(exit_code=1)
        journal = []
        with mock.patch.object(apfs_supervisor.selectors, 'DefaultSelector', _Selector), \
             mock.patch.object(apfs_supervisor.os, 'set_blocking'), \
             mock.patch.object(apfs_supervisor.os, 'read', side_effect=lambda fd, _size: chunks[fd].pop(0)), \
             mock.patch.object(apfs_supervisor.os, 'close'):
            final = apfs_supervisor.monitor(
                child, 99, 'volume', 500, lambda event, **data: journal.append((event, data)),
                clock=lambda: 1.0, phase_deadline=100)
        self.assertEqual(final['result']['status'], 'preserved')
        wait = next(data for event, data in journal if event == 'worker-wait')
        self.assertEqual(wait['actual_wait'], 1)
        self.assertFalse(wait['original_handle_retained'])

    def test_monitor_rejects_preserved_result_with_success_exit_or_unresolved_wait(self):
        records = _phase_records('settlement', 1)
        stdout = b''.join(json.dumps(row, separators=(',', ':')).encode() + b'\n'
                          for row in records)
        for child, expected in ((_ExitedChild(exit_code=0), 'inconsistent'),
                                (_ExitedChild(wait_error=subprocess.TimeoutExpired('worker', .01)), 'timed out')):
            chunks = {10: [stdout, b''], 11: [b'']}
            with self.subTest(expected=expected), \
                 mock.patch.object(apfs_supervisor.selectors, 'DefaultSelector', _Selector), \
                 mock.patch.object(apfs_supervisor.os, 'set_blocking'), \
                 mock.patch.object(apfs_supervisor.os, 'read', side_effect=lambda fd, _size: chunks[fd].pop(0)), \
                 mock.patch.object(apfs_supervisor.os, 'close'), \
                 self.assertRaisesRegex((CustodyError, subprocess.TimeoutExpired), expected):
                apfs_supervisor.monitor(child, 99, 'settlement', 500, lambda *_a, **_k: None,
                                        clock=lambda: 1.0, phase_deadline=100)

    def test_verified_preserved_journal_raises_typed_error_and_keeps_unresolved_pids(self):
        role = 'volume'
        result = dict(status='preserved', role=role, error='pressure acceptance not proved')
        rows = [dict(event='worker-preserved', **result),
                dict(event='controller-close', unresolved_pids=[19243, 19244])]
        data = b''.join(json.dumps(row, separators=(',', ':')).encode() + b'\n' for row in rows)
        final = dict(result=result, journal_bytes=len(data),
                     journal_sha256=hashlib.sha256(data).hexdigest())
        with mock.patch.object(apfs_packet, 'read_bound', return_value=data):
            with self.assertRaises(apfs_supervisor.PreservedWorkerError) as raised:
                apfs_supervisor.verify_final('/scratch/case', role, final)
        self.assertEqual(raised.exception.role, role)
        self.assertEqual(raised.exception.result, result)
        self.assertEqual(raised.exception.unresolved_pids, [19243, 19244])

    def test_preserved_journal_rejects_bad_digest_and_terminal_audit(self):
        result = dict(status='preserved', role='settlement', error='settlement incomplete')
        good_rows = [dict(event='worker-preserved', **result),
                     dict(event='controller-close', unresolved_pids=[])]
        for rows, digest_override in ((good_rows, '0' * 64),
                                      (good_rows + [dict(event='worker-preserved', **result)], None),
                                      ([dict(event='worker-complete', result=result), *good_rows], None),
                                      ([good_rows[0], dict(event='controller-close', unresolved_pids='unknown')], None)):
            data = b''.join(json.dumps(row, separators=(',', ':')).encode() + b'\n' for row in rows)
            final = dict(result=result, journal_bytes=len(data),
                         journal_sha256=digest_override or hashlib.sha256(data).hexdigest())
            with self.subTest(rows=rows), mock.patch.object(apfs_packet, 'read_bound', return_value=data):
                with self.assertRaises(CustodyError):
                    apfs_supervisor.verify_final('/scratch/case', 'settlement', final)

    def test_protocol_refuses_early_success_unannounced_deadline_wrong_role_and_pre_ready_final(self):
        cases = (
            ('early success', [dict(event='ready', role='volume', pid=818, overall=500),
                               dict(event='final', role='volume', result={'status': 'restored'},
                                    journal_sha256='a' * 64, journal_bytes=10,
                                    phase_deadlines={})], 'success before complete'),
            ('unannounced deadline', [*_phase_records('volume', 1)[:-1],
                dict(event='final', role='volume',
                     result=dict(status='preserved', role='volume', error='bounded failure'),
                     journal_sha256='a' * 64, journal_bytes=10,
                     phase_deadlines={'setup': 240.99, 'pressure': 90.99})], 'deadlines differ'),
            ('wrong role', [dict(event='ready', role='volume', pid=818, overall=500),
                            dict(event='final', role='settlement',
                                 result=dict(status='preserved', role='settlement', error='bounded failure'),
                                 journal_sha256='a' * 64, journal_bytes=10,
                                 phase_deadlines={})], 'fields/deadlines differ'),
            ('final before ready', [dict(event='final', role='volume',
                                         result=dict(status='preserved', role='volume', error='bounded failure'),
                                         journal_sha256='a' * 64, journal_bytes=10,
                                         phase_deadlines={})], 'ready differs'),
        )
        for label, values, reason in cases:
            with self.subTest(case=label):
                records = []
                with self.assertRaisesRegex(CustodyError, reason):
                    for value in values:
                        records.append(value)
                        apfs_supervisor._record_deadline(records, 'volume', 818,
                                                         500, 100, 1.0)

    def test_monitor_refuses_late_final_and_any_record_after_final(self):
        valid = _phase_records('volume', 1)
        late_clock = iter([1.0] * 8 + [240.99])
        with self.assertRaisesRegex(CustodyError, 'record received after active phase deadline'):
            _monitor_records(valid, clock=lambda: next(late_clock))

        with_extra = valid + [dict(event='phase', role='volume', phase='restoration', deadline=30)]
        # Use a role with a valid preserved terminal, then append a protocol record.
        with self.assertRaisesRegex(CustodyError, 'worker record after final'):
            _monitor_records(with_extra)

    def test_success_final_with_nonzero_actual_wait_is_rejected(self):
        records = [dict(event='ready', role='volume', pid=818, overall=500),
                   dict(event='phase', role='volume', phase='setup', deadline=200),
                   dict(event='phase', role='volume', phase='pressure', deadline=80),
                   dict(event='phase', role='volume', phase='restoration', deadline=20),
                   dict(event='final', role='volume', result={'status': 'restored'},
                        journal_sha256='a' * 64, journal_bytes=10,
                        phase_deadlines={'setup': 200, 'pressure': 80, 'restoration': 20})]
        with self.assertRaisesRegex(CustodyError, 'actual wait/final record inconsistent'):
            _monitor_records(records, exit_code=1)

    def test_preserved_journal_requires_matching_terminal_and_final_close_pair(self):
        result = dict(status='preserved', role='volume', error='frame reason')
        terminal = dict(event='worker-preserved', **result)
        close = dict(event='controller-close', unresolved_pids=[])
        cases = (
            [close],
            [terminal],
            [close, terminal, close],
            [dict(event='worker-preserved', status='preserved', role='volume',
                  error='journal reason'), close],
        )
        for rows in cases:
            with self.subTest(rows=rows):
                data = b''.join(
                    json.dumps(row, separators=(',', ':')).encode() + b'\n' for row in rows)
                final = dict(result=result, journal_bytes=len(data),
                             journal_sha256=hashlib.sha256(data).hexdigest())
                with mock.patch.object(apfs_packet, 'read_bound', return_value=data):
                    with self.assertRaises(CustodyError):
                        apfs_supervisor.verify_final('/scratch/case', 'volume', final)


if __name__ == '__main__':
    unittest.main()
