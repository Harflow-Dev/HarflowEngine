"""A timed-out wait retains the original helper handle as unresolved."""
import builtins
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from d16_runtime import apfs_supervisor


class _Stream:
    def fileno(self):
        return id(self) % 100000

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


class _Child:
    pid = 818

    def __init__(self):
        self.stdout, self.stderr = _Stream(), _Stream()
        self.polls = [None, None, 0, None]

    def poll(self):
        return self.polls.pop(0) if self.polls else None

    def wait(self, timeout=None):
        raise subprocess.TimeoutExpired('worker', timeout)

class ApfsSupervisorTests(unittest.TestCase):
    def test_wait_timeout_is_recorded_without_discarding_original_handle(self):
        child = _Child()
        control_read, control_write = os.pipe()
        records = [
            dict(event='ready', role='volume', pid=818, overall=500),
            dict(event='phase', role='volume', phase='setup', deadline=200),
            dict(event='phase', role='volume', phase='pressure', deadline=80),
            dict(event='phase', role='volume', phase='restoration', deadline=30),
            dict(event='final', role='volume', result={'status': 'restored'},
                 journal_sha256='a' * 64, journal_bytes=12,
                 phase_deadlines={'setup': 200, 'pressure': 80, 'restoration': 30}),
        ]
        stdout = ('\n'.join(json.dumps(row) for row in records) + '\n').encode()
        chunks = {child.stdout.fileno(): [stdout, b''], child.stderr.fileno(): [b'']}
        journal = []
        with mock.patch.object(apfs_supervisor.selectors, 'DefaultSelector', _Selector), \
             mock.patch.object(apfs_supervisor.os, 'set_blocking'), \
             mock.patch.object(apfs_supervisor.os, 'read', side_effect=lambda fd, _size: chunks[fd].pop(0)), \
             self.assertRaises(subprocess.TimeoutExpired):
            apfs_supervisor.monitor(child, control_write, 'volume', 500,
                                    lambda event, **values: journal.append((event, values)),
                                    clock=lambda: 1)
        os.close(control_read)
        wait = next(value for event, value in journal if event == 'worker-wait')
        self.assertIsNone(wait['actual_wait'])
        self.assertIsNone(wait['observed_exit'])
        self.assertTrue(wait['original_handle_retained'])
        self.assertTrue(wait['no_signal'])

    def test_selector_constructor_failure_closes_control_and_keeps_child(self):
        child = _Child()
        control_read, control_write = os.pipe()
        journal = []
        with mock.patch.object(apfs_supervisor.selectors, 'DefaultSelector',
                               side_effect=OSError('selector unavailable')), \
             self.assertRaisesRegex(OSError, 'selector unavailable'):
            apfs_supervisor.monitor(child, control_write, 'volume', 500,
                                    lambda event, **values: journal.append((event, values)),
                                    clock=lambda: 1)
        with self.assertRaises(OSError):
            os.fstat(control_write)
        os.close(control_read)
        wait = next(values for event, values in journal if event == 'worker-wait')
        self.assertIsNone(wait['actual_wait'])
        self.assertTrue(wait['original_handle_retained'])
        self.assertTrue(wait['no_signal'])

    def test_bootstrap_digest_mismatch_precedes_json_manifest_and_private_import(self):
        with tempfile.TemporaryDirectory() as temporary:
            base = Path(temporary)
            (base / 'packet.json').write_bytes(b'not json')
            imported = []
            original = builtins.__import__

            def guarded(name, *args, **kwargs):
                if name.startswith('d16_runtime'):
                    imported.append(name)
                return original(name, *args, **kwargs)

            argv = ['python', str(base), '3', '0' * 64]
            with mock.patch.object(sys, 'argv', argv), \
                 mock.patch.object(builtins, '__import__', side_effect=guarded), \
                 self.assertRaises(AssertionError):
                exec(compile(apfs_supervisor.BOOTSTRAP, '<apfs-bootstrap>', 'exec'),
                     {'__name__': '__main__'})
            self.assertEqual(imported, [])


if __name__ == '__main__':
    unittest.main()
