"""Fake-only coverage for the opt-in actual-original sampler join."""

import unittest
from types import SimpleNamespace
from unittest import mock

from d16_runtime.held_writer_collector import Collector
from d16_runtime.held_writer_collector_original_receipts import OriginalReceiptTransport
from d16_runtime.held_writer_owned_metadata_identity import OwnedMetadataIdentityTransport
from d16_runtime.held_writer_native_wait import NativeWait
from d16_runtime.pid_trace_host import Refusal
from d16_runtime.pid_trace_kernel import argv as kernel_argv
from d16_runtime.pid_trace_observer import PS
from test_d16_held_writer_sampler_system import BOOT
from d16_runtime.policy import CustodyError
import test_d16_held_writer_host_connect as host_connect_test_module
from d16_runtime.held_writer_host_connect import Admission


class CollectorOriginalInputTests(unittest.TestCase):
    class Stream:
        def __init__(self):
            self.closed = False
            self.close_count = 0

        def fileno(self):
            return 41

        def close(self):
            self.closed = True
            self.close_count += 1

    class Guard:
        def call(self, function, *args):
            return function(*args)

        def check(self):
            pass

    class FakeMeta:
        def __init__(self, writer):
            self.config = {'kernel_reader': '/private/kernel-reader'}
            self.clock = lambda: 1.0
            self.metadata_serial = 0
            self.metadata_role = None
            self.loss = None
            self.journal_failed = False
            self.raw = {}
            self.process = SimpleNamespace(stdin=CollectorOriginalInputTests.Stream())
            self.writer = writer
            self.write = writer
            self.wait_calls = 0
            self.start_calls = 0
            self.registry = {}

        def _start(self, role, argv, *, control=False):
            self.start_calls += 1
            self.metadata_role = role
            self.registry[role] = {'process': self.process, 'argv': tuple(argv)}

        def set_blocking(self, *_args):
            pass

        def _settle_metadata(self, _deadline):
            self.wait_calls += 1
            role = self.metadata_role
            self.raw[role + '_stdout'] = b''
            self.raw[role + '_stderr'] = b''
            return {'wait': 0}

    def make_collector(self, writer):
        collector = object.__new__(Collector)
        collector.original_bindings = {'guard': self.Guard()}
        collector.meta = self.FakeMeta(writer)
        collector.input_uncertain = False
        collector.binding_active = False
        collector.metadata_inputs = {}
        return collector

    def test_partial_and_interrupted_kernel_writes_keep_original_stdin_open(self):
        writers = ((lambda _fd, data: len(data) - 1, Refusal),
                   (lambda *_args: (_ for _ in ()).throw(KeyboardInterrupt('write interrupted')),
                    KeyboardInterrupt))
        for writer, error in writers:
            with self.subTest(error=error.__name__), self.assertRaises(error):
                collector = self.make_collector(writer)
                Collector._original_input(collector, ('/private/kernel-reader',), 10.0, b'701\n')
            self.assertFalse(collector.meta.process.stdin.closed)
            self.assertEqual(collector.meta.process.stdin.close_count, 0)
            self.assertEqual(collector.meta.wait_calls, 0)
            self.assertEqual(collector.meta.start_calls, 1)
            self.assertIsNotNone(collector.meta.metadata_role)
            self.assertTrue(collector.input_uncertain)
            with self.assertRaisesRegex(Refusal, 'input_uncertain'):
                collector.metadata(('/private/kernel-reader',), 10.0, input_data=b'702\n')
            self.assertEqual(collector.meta.wait_calls, 0)

    def test_complete_kernel_write_closes_once_then_uses_original_settlement(self):
        collector = self.make_collector(lambda _fd, data: len(data))
        output = Collector._original_input(
            collector, ('/private/kernel-reader',), 10.0, b'701\n')
        self.assertEqual(output, b'')
        self.assertTrue(collector.meta.process.stdin.closed)
        self.assertEqual(collector.meta.process.stdin.close_count, 1)
        self.assertEqual(collector.meta.wait_calls, 1)

    def test_complete_kernel_write_retains_exact_input_under_original_serial(self):
        collector = self.make_collector(lambda _fd, data: len(data))

        Collector._original_input(
            collector, ('/private/kernel-reader',), 10.0, b'701\n')

        self.assertEqual(collector.metadata_inputs, {1: b'701\n'})
        self.assertFalse(collector.input_uncertain)

    def test_partial_or_failed_close_never_retains_kernel_request_bytes(self):
        for name, writer, close in (
                ('partial', lambda _fd, data: len(data)-1, None),
                ('close', lambda _fd, data: len(data),
                 lambda: (_ for _ in ()).throw(OSError('close failed')))):
            with self.subTest(failure=name):
                collector = self.make_collector(writer)
                if close is not None:
                    collector.meta.process.stdin.close = close

                with self.assertRaises((Refusal, OSError)):
                    Collector._original_input(
                        collector, ('/private/kernel-reader',), 10.0, b'701\n')

                self.assertEqual(collector.metadata_inputs, {})
                self.assertTrue(collector.input_uncertain)


class HostCollectorAdmissionTests(unittest.TestCase):
    class Stream:
        def __init__(self, fd): self.fd = fd
        def fileno(self): return self.fd

    class Process:
        def __init__(self, pid):
            self.pid, self.returncode, self.stdin = pid, None, None
            self.stdout, self.stderr = HostCollectorAdmissionTests.Stream(pid * 2), HostCollectorAdmissionTests.Stream(pid * 2 + 1)

    def make_host(self, *, invalid=None):
        host = host_connect_test_module.HostConnectTests().make_host()
        host.token, host.admitted = object(), {}
        host.sampling = SimpleNamespace(registry=SimpleNamespace(_io=None))
        host.admission = Admission(registry=object(), probe=lambda *_args: {})
        calls = []

        def factory(guard, now_ns, retain):
            def popen(*_args, **_kwargs):
                child = self.Process(900 + len(calls))
                calls.append(child)
                retain(child)
                return child
            raw_popen = popen

            def wait_factory(child):
                return NativeWait(child, original_type=self.Process,
                    waitpid=lambda pid, _flags: (pid, 0), now_ns=now_ns,
                    park=lambda _delay: None, recorder=lambda *_args: None)

            def selector_factory():
                return SimpleNamespace(register=lambda *_args: None,
                    unregister=lambda *_args: None, select=lambda _timeout: ())

            options = dict(popen=guard.wrap(popen), selector_factory=selector_factory,
                clock=lambda: 1.0, reader=guard.wrap(lambda *_args: b''),
                set_blocking=guard.wrap(lambda *_args: None), writer=guard.wrap(lambda *_args: 0),
                pause=guard.wrap(lambda *_args: None), journal=guard.wrap(lambda *_args: None),
                raw_sink=None, now_ns=now_ns,
                native_wait_factory=guard.wrap(wait_factory))
            config = {'cwd': '/scratch', 'env': {}, 'trace_prefix': ('/fake',),
                'metadata_argv': (), 'kernel_reader': '/private/kernel'}
            trace = OriginalReceiptTransport(config, **options)
            boot = 'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa' if invalid == 'boot' else host.boot
            prereap = 'census-prereap' if invalid == 'prereap' else 'bsdinfo-prereap'
            parent = 81 if invalid == 'parent' else 80
            uid = 502 if invalid == 'uid' else 503
            meta = OwnedMetadataIdentityTransport(config, metadata_query=guard.wrap(lambda _child: None),
                census_query=guard.wrap(lambda _child: None), expected_parent_pid=parent,
                expected_boot=boot, expected_uid=uid, prereap_kind=prereap, **options)
            if invalid == 'census_binding': meta._census_binding = lambda _child: None
            bindings = {'guard': guard, 'now_ns': now_ns,
                'trace': {'_wait_factory': trace._wait_factory, '_native_reader': trace._native_reader},
                'meta': {'_wait_factory': meta._wait_factory, '_native_reader': meta._native_reader,
                    '_metadata_query': meta._metadata_query, '_census_query': meta._census_query}}
            collector = Collector(trace_io=trace, metadata_io=meta,
                observer=SimpleNamespace(reader=None, inventory_reader=None), clock=lambda: 1.0,
                now_ns=now_ns, journal=lambda *_args: None, original_bindings=bindings)
            collector._test_raw_popen = raw_popen
            if invalid == 'callback': bindings['meta']['_metadata_query'] = lambda _child: None
            if invalid == 'state': meta._identity_query_active = True
            return collector

        host.collector_factory = factory
        host.token = object()
        ready = host.now_ns()
        row = dict(pid=503, ppid=80, uid=503, birth=[10, 1], boot=host.boot,
            path='/private/ctl', alive=True)
        supervisor = dict(pid=80, ppid=1, uid=503, birth=[9, 1], boot=host.boot,
            path='/private/python', alive=True)
        host.admitted = dict(writer=row, supervisor=supervisor, case=host.base,
            boot=host.boot, ready_ns=ready, checkpoint_ok=True, keeper_open=True,
            permission=dict(case=host.base, boot=host.boot, writer_pid=503))
        host.sampling = SimpleNamespace(registry=SimpleNamespace(_io=None))
        return host, calls

    def test_actual_host_start_accepts_exact_bindings_and_guards_ports(self):
        host, calls = self.make_host()
        token = host.token
        with mock.patch.object(Collector, 'start', autospec=True, return_value=None):
            host.collector_start(token, host.now_ns() + 10**9)
        self.assertEqual(len(calls), 0)
        self.assertIs(host.collector.original_bindings['guard'], host.guard)
        self.assertIs(host.collector.trace._wait_factory,
            host.collector.original_bindings['trace']['_wait_factory'])
        self.assertIs(host.collector.meta._metadata_query,
            host.collector.original_bindings['meta']['_metadata_query'])
        self.assertIsNot(host.collector.trace.popen, host.collector._test_raw_popen)
        sentinel = KeyboardInterrupt('guarded public port')
        host.guard.original = sentinel
        with self.assertRaises(KeyboardInterrupt) as caught:
            host.collector.trace.popen(('/fake',))
        self.assertIs(caught.exception, sentinel)
        self.assertEqual(calls, [])

    def test_actual_host_start_refuses_callback_drift_and_nonempty_identity_state(self):
        for invalid in ('callback', 'state'):
            host, calls = self.make_host(invalid=invalid)
            with self.subTest(invalid=invalid), mock.patch.object(Collector, 'start', autospec=True) as start:
                with self.assertRaises(CustodyError):
                    host.collector_start(host.token, host.now_ns() + 10**9)
                start.assert_not_called()
            self.assertEqual(calls, [])

    def test_actual_host_start_refuses_wrong_identity_configuration(self):
        for invalid in ('boot', 'prereap', 'uid', 'parent', 'census_binding'):
            host, calls = self.make_host(invalid=invalid)
            error = Refusal if invalid == 'uid' else CustodyError
            with self.subTest(invalid=invalid), mock.patch.object(Collector, 'start', autospec=True) as start:
                with self.assertRaises(error):
                    host.collector_start(host.token, host.now_ns() + 10**9)
                start.assert_not_called()
            self.assertEqual(calls, [])


class CollectorSetupFailureTests(unittest.TestCase):
    class BadInput:
        closed = False
        def fileno(self): raise OSError('synthetic fileno failure')
        def close(self): self.closed = True

    class Process:
        def __init__(self, pid):
            self.pid, self.args, self.returncode = pid, (), None
            self.stdin = CollectorSetupFailureTests.BadInput()
            self.stdout = HostCollectorAdmissionTests.Stream(pid * 2)
            self.stderr = HostCollectorAdmissionTests.Stream(pid * 2 + 1)
            self.poll_calls = 0
        def poll(self):
            self.poll_calls += 1
            return None

    class Guard:
        original = None
        def check(self):
            if self.original is not None: raise self.original
        def call(self, function, *args):
            self.check()
            return function(*args)

    def make_collector(self, *, metadata_argv=None, with_bindings=True):
        child = self.Process(990)
        calls = []
        now_ns = lambda: 100
        guard = self.Guard()
        def popen(argv, **_kwargs):
            calls.append(tuple(argv))
            child.args = tuple(argv)
            return child
        def wait_factory(original):
            return NativeWait(original, original_type=self.Process,
                waitpid=lambda *_args: self.fail('must not wait'), now_ns=now_ns,
                park=lambda _delay: None, recorder=lambda *_args: None)
        reader = lambda *_args: b''
        metadata_query, census_query = lambda _child: None, lambda _child: None
        options = dict(popen=popen, selector_factory=lambda: object(), clock=lambda: 1.0,
            reader=reader, set_blocking=lambda *_args: None, writer=lambda *_args: 4,
            pause=lambda _delay: None, journal=lambda _row: None, raw_sink=None,
            now_ns=now_ns, native_wait_factory=wait_factory)
        argv = kernel_argv('/private/kernel')
        config = {'cwd': '/scratch', 'env': {},
            'metadata_argv': (argv,) if metadata_argv is None else metadata_argv,
            'kernel_reader': '/private/kernel'}
        trace = OriginalReceiptTransport(config, **options)
        meta = OwnedMetadataIdentityTransport(config, metadata_query=metadata_query,
            census_query=census_query, expected_parent_pid=80, expected_boot=BOOT,
            prereap_kind='bsdinfo-prereap', **options)
        original_bindings = {'guard': guard, 'now_ns': now_ns,
            'trace': {'_wait_factory': trace._wait_factory, '_native_reader': trace._native_reader},
            'meta': {'_wait_factory': meta._wait_factory, '_native_reader': meta._native_reader,
                '_metadata_query': meta._metadata_query, '_census_query': meta._census_query}}
        collector = Collector(trace_io=trace, metadata_io=meta,
            observer=SimpleNamespace(reader=None, inventory_reader=None), clock=lambda: 1.0,
            now_ns=now_ns, journal=lambda *_args: None,
            original_bindings=original_bindings if with_bindings else None)
        return collector, child, calls, argv

    def test_startup_failure_after_acquisition_preserves_original_and_latches_input(self):
        collector, child, calls, argv = self.make_collector()
        meta = collector.meta
        with self.assertRaises(OSError):
            collector.metadata(argv, 10.0, input_data=b'701\n')
        self.assertIs(meta.retained_originals['metadata_1'], child)
        self.assertTrue(collector.input_uncertain)
        self.assertFalse(child.stdin.closed)
        self.assertEqual(child.poll_calls, 0)
        self.assertEqual(meta.retained_waiters, {})
        with self.assertRaisesRegex(Refusal, 'input_uncertain'):
            collector.metadata(argv, 10.0, input_data=b'701\n')
        self.assertEqual(calls, [tuple(argv)])
        self.assertEqual(child.poll_calls, 0)

    def test_unrepresentable_pid_and_unlisted_argv_refuse_before_acquisition(self):
        for data in (b'2147483648\n', b'9999999999\n'):
            collector, child, calls, argv = self.make_collector()
            with self.subTest(data=data), self.assertRaisesRegex(Refusal, 'kernel_pid_bytes'):
                collector.metadata(argv, 10.0, input_data=data)
            self.assertEqual(calls, [])
            self.assertFalse(collector.input_uncertain)
            self.assertEqual(child.poll_calls, 0)

        collector, _child, calls, argv = self.make_collector(metadata_argv=())
        with self.assertRaisesRegex(Refusal, 'metadata_argv_not_pinned'):
            collector.metadata(argv, 10.0, input_data=b'701\n')
        self.assertEqual(calls, [])

    def test_opted_in_metadata_transport_requires_exact_original_bindings(self):
        with self.assertRaisesRegex(Refusal, 'original_binding_required'):
            self.make_collector(with_bindings=False)


if __name__ == '__main__':
    unittest.main()
