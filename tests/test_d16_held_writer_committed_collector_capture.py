"""Fake-only structural tests for captured collector originals."""

import json
import subprocess
import unittest
from dataclasses import replace
from types import SimpleNamespace

from d16_runtime.held_writer_collector import Collector, PREFIX
from d16_runtime.held_writer_committed_collector_capture import (
    Pins, Transcript, decode_structural,
)
from d16_runtime.held_writer_committed_collector_producer import produce
from d16_runtime.held_writer_collector_original_receipts import OriginalReceiptTransport
from d16_runtime.held_writer_native_wait import NativeWait
from d16_runtime.held_writer_owned_metadata_identity import (
    CensusObservation, MetadataKernelObservation, OwnedMetadataIdentityTransport,
)
from d16_runtime.pid_trace_kernel import argv as kernel_argv
from d16_runtime.pid_trace_observer import PS
from d16_runtime.policy import CustodyError
from d16_runtime.held_writer_committed_collector import Binding


BOOT = '12345678-1234-1234-1234-123456789abc'
SUPERVISOR = 80
WRITER = 700
ROOT_TRACER = 900
LEAF_TRACER = 901
READY_NS = 10_000_000_000
KERNEL_READER = '/private/pinned/kernel-reader'


class Pipe:
    def __init__(self, fd):
        self.fd = fd
        self.closed = False
        self.close_count = 0

    def fileno(self):
        return self.fd

    def close(self):
        self.closed = True
        self.close_count += 1


class Child:
    def __init__(self, pid, argv, control):
        self.pid = pid
        self.argv = tuple(argv)
        self.args = tuple(argv)
        self.stdin = Pipe(pid*10) if control else None
        self.stdout = Pipe(pid*10+1)
        self.stderr = Pipe(pid*10+2)
        self.returncode = None
        self.input_data = None
        self.queues = None


class Selector:
    def __init__(self):
        self.registered = {}

    def register(self, stream, _events, data):
        self.registered[stream] = SimpleNamespace(fileobj=stream, data=data)

    def unregister(self, stream):
        self.registered.pop(stream)

    def select(self, _timeout):
        return [(key, 1) for key in tuple(self.registered.values())]


class Tick:
    def __init__(self, base=READY_NS):
        self.value = base

    def __call__(self):
        self.value += 10
        return self.value


class Guard:
    def call(self, function, *args, **kwargs):
        return function(*args, **kwargs)

    def check(self):
        pass


class CollectorFixture:
    def __init__(self, *, final_elapsed_ns=0, boot=BOOT, supervisor=SUPERVISOR,
                 writer=WRITER, clock_base=READY_NS, trace_stdout=b'root tracer output\n'):
        self.final_elapsed_ns = final_elapsed_ns
        self.boot, self.supervisor, self.writer = boot, supervisor, writer
        self.clock_base, self.trace_stdout = clock_base, trace_stdout
        self.now_ns = Tick(clock_base)
        self.children = {}
        self.next_pid = ROOT_TRACER
        self.ps_calls = 0
        self.initial_census = (
            f'{ROOT_TRACER} {supervisor} 0 /usr/bin/sudo\n'
            f'{LEAF_TRACER} {ROOT_TRACER} 0 /usr/bin/fs_usage\n').encode('ascii')
        self.final_census = b'1 0 0 /sbin/launchd\n'
        self.final_census_rows = [dict(pid=1, ppid=0, uid=0,
                                       comm='/sbin/launchd')]
        self.kernel_argv = tuple(kernel_argv(KERNEL_READER))
        self.trace_argv = (*PREFIX, str(writer))
        trace, trace_binding = self._transport(
            OriginalReceiptTransport,
            {'cwd': '/scratch', 'env': {}, 'trace_prefix': PREFIX,
             'metadata_argv': ()})
        def metadata_identity(child):
            return MetadataKernelObservation(child.pid, supervisor, 503, boot,
                20_000+child.pid, 2, 'bsdinfo-prereap', 5)
        def census_identity(child):
            return CensusObservation(child.pid, supervisor, 503, 0, boot,
                20_000+child.pid, 2, 'census-prereap', 5)
        meta, meta_binding = self._transport(
            OwnedMetadataIdentityTransport,
            {'cwd': '/scratch', 'env': {},
             'metadata_argv': (tuple(PS), self.kernel_argv),
             'kernel_reader': KERNEL_READER},
            metadata_query=metadata_identity, census_query=census_identity,
            expected_parent_pid=supervisor, expected_boot=boot,
            prereap_kind='bsdinfo-prereap')

        self.trace, self.meta = trace, meta
        self.guard = Guard()
        bindings = {'guard': self.guard, 'now_ns': self.now_ns,
            'trace': trace_binding, 'meta': meta_binding}
        self.collector = Collector(trace_io=trace, metadata_io=meta,
            observer=SimpleNamespace(reader=None, inventory_reader=None),
            clock=lambda: self.now_ns()/1e9, now_ns=self.now_ns,
            journal=lambda _record: None, original_bindings=bindings)
        self.pins = Pins(Binding('a'*64, 'b'*32, 'c'*32, boot, 'd'*32),
            KERNEL_READER, writer, supervisor, READY_NS+90_000_000_000)

    def _transport(self, transport_type, config, **extra):
        def popen(argv, *, stdin, **_kwargs):
            child = Child(self.next_pid, argv, stdin is subprocess.PIPE)
            self.next_pid += 1
            self.children[child.pid] = child
            return child

        def wait_factory(child):
            return NativeWait(child, original_type=Child,
                waitpid=lambda pid, _flags: (pid, 0), now_ns=self.now_ns,
                park=lambda _seconds: None, recorder=lambda *_args: None)

        selector = Selector()
        def payload(child):
            if child.argv == self.trace_argv:
                return self.trace_stdout
            if child.argv == tuple(PS):
                self.ps_calls += 1
                if self.ps_calls == 2 and self.final_elapsed_ns:
                    self.now_ns.value = READY_NS + self.final_elapsed_ns
                return self.initial_census if self.ps_calls == 1 else self.final_census
            if child.argv == self.kernel_argv:
                pid = int(child.input_data[:-1])
                parent = self.supervisor if pid == ROOT_TRACER else ROOT_TRACER
                row = dict(pid=pid, parent=parent, uid=0, status=1,
                    start_seconds=30_000+pid, start_microseconds=2, boot=self.boot)
                return b'D16-KERNEL '+json.dumps(row, separators=(',', ':')).encode('ascii')+b'\n'
            raise AssertionError(child.argv)

        def read(fd, _count):
            child = next(row for row in self.children.values()
                         if fd in (row.stdout.fd, row.stderr.fd))
            stream = child.stdout if fd == child.stdout.fd else child.stderr
            if child.queues is None:
                child.queues = {child.stdout.fd: [payload(child), b''],
                                child.stderr.fd: [b'']}
            queue = child.queues[fd]
            return queue.pop(0) if queue else b''

        def writer(fd, data):
            child = next(row for row in self.children.values()
                         if row.stdin is not None and row.stdin.fd == fd)
            child.input_data = data
            return len(data)

        options = dict(popen=popen, selector_factory=lambda: selector,
            clock=lambda: self.now_ns()/1e9, reader=read,
            set_blocking=lambda *_args: None, writer=writer,
            pause=lambda _seconds: None, journal=lambda _row: None,
            raw_sink=None, now_ns=self.now_ns, native_wait_factory=wait_factory)
        if transport_type is OwnedMetadataIdentityTransport:
            options.update(extra)
        transport = transport_type(config, **options)
        binding = {'_wait_factory': transport._wait_factory,
                   '_native_reader': transport._native_reader}
        if transport_type is OwnedMetadataIdentityTransport:
            binding.update(_metadata_query=transport._metadata_query,
                           _census_query=transport._census_query)
        return transport, binding

    def capture(self):
        self.trace._start('trace', self.trace_argv)
        while not all(self.trace.registry['trace']['eof'].values()):
            self.trace._pump(100.0)

        self.collector.ready_ns = READY_NS
        self.collector.start_ns = self.clock_base+10
        self.collector.start_post_ns = self.clock_base+20
        self.collector.metadata(self.kernel_argv, 100.0,
                                input_data=f'{ROOT_TRACER}\n'.encode('ascii'))
        self.collector.metadata(tuple(PS), 100.0)
        self.collector.metadata(self.kernel_argv, 100.0,
                                input_data=f'{LEAF_TRACER}\n'.encode('ascii'))
        self.collector.metadata(tuple(PS), 100.0)
        self.collector.chain = [
            dict(pid=ROOT_TRACER, ppid=self.supervisor, uid=0,
                 birth=[30_000+ROOT_TRACER, 2], boot=self.boot,
                 path='/usr/bin/sudo', alive=True),
            dict(pid=LEAF_TRACER, ppid=ROOT_TRACER, uid=0,
                 birth=[30_000+LEAF_TRACER, 2], boot=self.boot,
                 path='/usr/bin/fs_usage', alive=True),
        ]
        self.collector.candidates = [dict(pid=ROOT_TRACER, ppid=self.supervisor),
                                     dict(pid=LEAF_TRACER, ppid=ROOT_TRACER)]
        self.collector.final_census = self.final_census_rows
        # This source stage explicitly trusts its caller's captured lifecycle
        # settlement and does not derive Collector.Result or healthy eligibility.
        self.collector.bound = True
        self.collector.settled = True

    def document(self):
        self.capture()
        raw = produce(self.collector, pins=self.pins)
        return raw, decode_structural(raw, pins=self.pins)


class CommittedCollectorCaptureTests(unittest.TestCase):
    def capture_document(self):
        fixture = CollectorFixture()
        raw, transcript = fixture.document()
        return fixture, raw, transcript

    def test_captures_real_original_transport_buffers_without_final_proof(self):
        _fixture, raw, transcript = self.capture_document()

        self.assertIs(type(transcript), Transcript)
        self.assertEqual(transcript.original_pid, ROOT_TRACER)
        self.assertEqual(transcript.raw_status, 0)
        self.assertEqual(transcript.stdout, b'root tracer output\n')
        self.assertEqual([row.serial for row in transcript.metadata], [1, 2, 3, 4])
        self.assertEqual([row.request for row in transcript.metadata],
                         [f'{ROOT_TRACER}\n'.encode(), None,
                          f'{LEAF_TRACER}\n'.encode(), None])
        self.assertEqual(dict(transcript.chain[0])['birth'],
                         (30_000+ROOT_TRACER, 2))
        self.assertIn(b'"variant":"captured"', raw)
        self.assertNotIn('result', vars(transcript))
        self.assertNotIn('proof', vars(transcript))

    def test_final_census_after_ready_plus_sixty_seconds_is_structurally_accepted(self):
        fixture = CollectorFixture(final_elapsed_ns=60_000_000_000)
        raw, transcript = fixture.document()
        final_registry = json.loads(raw)['metadata'][-1]['registry']
        self.assertGreater(final_registry['eof_ns']['stdout'],
                           READY_NS+60_000_000_000)
        self.assertIs(type(transcript), Transcript)

    def test_exact_settlement_deadline_timestamp_is_rejected(self):
        fixture, raw, _transcript = self.capture_document()
        document = json.loads(raw)
        document['root']['registry']['wait_ns'] = fixture.pins.settlement_deadline_ns
        with self.assertRaisesRegex(CustodyError, 'original_wait_time'):
            decode_structural(self.encode(document), pins=fixture.pins)

    def test_original_pipe_substitution_after_settlement_refuses_production(self):
        fixture = CollectorFixture()
        fixture.capture()
        binding = fixture.meta._bindings['metadata_1']
        pipes = list(binding[2])
        pipes[1] = Pipe(pipes[1].fd)
        fixture.meta._bindings['metadata_1'] = (*binding[:2], tuple(pipes))
        with self.assertRaisesRegex(CustodyError, 'source_original_stream_binding'):
            produce(fixture.collector, pins=fixture.pins)

    def test_malformed_chain_pid_and_kernel_target_refusals_are_normalized(self):
        fixture, raw, _transcript = self.capture_document()
        document = json.loads(raw)
        document['chain'][1]['pid'] = '901'
        with self.assertRaisesRegex(CustodyError, 'integer'):
            decode_structural(self.encode(document), pins=fixture.pins)

        document = json.loads(raw)
        document['metadata'][0]['request'] = f'{LEAF_TRACER}\n'.encode().hex()
        with self.assertRaisesRegex(CustodyError, 'raw_parser_refusal'):
            decode_structural(self.encode(document), pins=fixture.pins)

    def test_producer_requires_bound_source_valid_inputs_and_exact_identity_roster(self):
        fixture = CollectorFixture()
        fixture.capture()
        fixture.collector.bound = False
        with self.assertRaisesRegex(CustodyError, 'source_bound_collector'):
            produce(fixture.collector, pins=fixture.pins)

        fixture = CollectorFixture()
        fixture.capture()
        fixture.collector.metadata_inputs[1] = b'999\n'
        with self.assertRaisesRegex(CustodyError, 'raw_parser_refusal'):
            produce(fixture.collector, pins=fixture.pins)

        fixture = CollectorFixture()
        fixture.capture()
        request = fixture.collector.metadata_inputs.pop(1)
        fixture.collector.metadata_inputs[2] = request
        with self.assertRaisesRegex(CustodyError, 'source_missing_input'):
            produce(fixture.collector, pins=fixture.pins)

        fixture = CollectorFixture()
        fixture.capture()
        fixture.meta._identity_rows.pop('metadata_1')
        with self.assertRaisesRegex(CustodyError, 'source_identity_roster'):
            produce(fixture.collector, pins=fixture.pins)

    def test_producer_rejects_changed_original_wait_and_pin_drift(self):
        fixture = CollectorFixture()
        fixture.capture()
        fixture.meta._receipts['metadata_1']['raw_wait'] = (999, 0)
        with self.assertRaisesRegex(CustodyError, 'source_original_binding'):
            produce(fixture.collector, pins=fixture.pins)

        fixture, raw, _transcript = self.capture_document()
        with self.assertRaisesRegex(CustodyError, 'original_argv_pid'):
            decode_structural(raw, pins=replace(fixture.pins, kernel_reader='/private/other'))
        with self.assertRaisesRegex(CustodyError, 'integer'):
            decode_structural(raw, pins=replace(fixture.pins, settlement_deadline_ns=True))

    def test_noncanonical_extra_and_duplicate_fields_are_rejected(self):
        fixture, raw, _transcript = self.capture_document()
        extra = json.loads(raw)
        extra['unexpected'] = True
        with self.assertRaisesRegex(CustodyError, 'exact_fields'):
            decode_structural(self.encode(extra), pins=fixture.pins)
        duplicate = raw.replace(b'{"binding":', b'{"binding":{},"binding":', 1)
        with self.assertRaisesRegex(CustodyError, 'duplicate_key'):
            decode_structural(duplicate, pins=fixture.pins)

    def test_structural_decode_rejects_root_raw_wait_replacement(self):
        fixture, raw, _transcript = self.capture_document()
        document = json.loads(raw)
        document['root']['original']['raw_wait'][0] += 1
        with self.assertRaisesRegex(CustodyError, 'raw_wait_pid'):
            decode_structural(self.encode(document), pins=fixture.pins)

    def test_structural_decode_rejects_metadata_serial_request_and_identity_drift(self):
        mutations = (
            ('serial', lambda d: d['metadata'][1].update(serial=1), 'metadata_serial'),
            ('request', lambda d: d['metadata'][0].update(request='2b34'), 'kernel_pid_request'),
            ('request_target', lambda d: d['metadata'][0].update(
                request=f'{LEAF_TRACER}\n'.encode().hex()), 'kernel_record_shape'),
            ('uid', lambda d: (d['metadata'][0]['identity']['identity'].update(uid=0),
                d['metadata'][0]['identity']['observation'].update(uid=0)),
             'metadata_original_uid'),
            ('unknown_eof', lambda d: d['metadata'][0]['original']['eof'].update(stdout=False),
             'dual_read_zero'),
            ('reversed_wait_stamps', lambda d: d['metadata'][0]['original'].update(
                wait_ns=d['metadata'][0]['registry']['wait_ns']+1), 'original_wait_time'),
        )
        for name, mutate, reason in mutations:
            with self.subTest(name=name):
                fixture, raw, _transcript = self.capture_document()
                document = json.loads(raw)
                mutate(document)
                expected_reason = 'raw_parser_refusal' if name == 'request_target' else reason
                with self.assertRaisesRegex(CustodyError, expected_reason):
                    decode_structural(self.encode(document), pins=fixture.pins)

    def test_structural_decode_rejects_lost_chain_census_and_wrong_boot_pins(self):
        mutations = (
            ('chain_birth', lambda d: d['chain'][0]['birth'].__setitem__(0, 1),
             'chain_kernel_corroboration'),
            ('final_census', lambda d: d['final_census'].append(
                dict(pid=ROOT_TRACER, ppid=SUPERVISOR, uid=0, comm='/usr/bin/sudo')),
             'final_raw_census'),
            ('binding', lambda d: d['binding'].update(boot='aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa'),
             'canonical_binding'),
        )
        for name, mutate, reason in mutations:
            with self.subTest(name=name):
                fixture, raw, _transcript = self.capture_document()
                document = json.loads(raw)
                mutate(document)
                with self.assertRaisesRegex(CustodyError, reason):
                    decode_structural(self.encode(document), pins=fixture.pins)

    @staticmethod
    def encode(document):
        return json.dumps(document, sort_keys=True, separators=(',', ':')).encode('ascii')


if __name__ == '__main__':
    unittest.main()
