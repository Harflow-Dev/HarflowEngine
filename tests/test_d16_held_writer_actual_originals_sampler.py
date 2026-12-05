"""Fake-only sampler and no-creation admission coverage for D16."""

import unittest

from d16_runtime.held_writer_owned_metadata_identity import (
    CensusObservation, MetadataKernelObservation, bind_census_provider,
    OwnedMetadataIdentityTransport,
)
from d16_runtime.held_writer_sampler_system import SamplerSystem
from d16_runtime.held_writer_collector_original_receipts import OriginalReceiptTransport
from d16_runtime.held_writer_collector_no_creation import NoCreation
from d16_runtime.held_writer_native_wait import NativeWait
from d16_runtime.pid_trace_host import Refusal
from d16_runtime.pid_trace_observer import PS
from d16_runtime.pid_trace_kernel import argv as kernel_argv
from test_d16_held_writer_sampler_system import BOOT, FakeChild, SamplerSystemFixture
from d16_runtime.policy import CustodyError


class ActualOriginalSamplerTests(unittest.TestCase):
    def make_system(self, *, interrupt_census=False):
        fixture = SamplerSystemFixture()
        retained = []
        query_calls = []
        expected_parent = 700

        def popen(argv, **kwargs):
            child = fixture.popen(argv, **kwargs)
            child.args = tuple(argv)
            return child

        def metadata_factory(boot, parent):
            self.assertEqual((boot, parent), (BOOT, expected_parent))

            def metadata_query(child):
                query_calls.append(('bsdinfo', child.pid, tuple(child.args)))
                return MetadataKernelObservation(child.pid, expected_parent, 503,
                    BOOT, 2000 + child.pid, 1, 'bsdinfo-prereap', 5)

            def census_query(child):
                query_calls.append(('census', child.pid, tuple(child.args)))
                if interrupt_census:
                    raise KeyboardInterrupt('synthetic census interruption')
                return CensusObservation(child.pid, expected_parent, 503, 0,
                    BOOT, 2000 + child.pid, 1, 'live', 2)

            return metadata_query, census_query

        system = SamplerSystem(
            pinned=fixture.pinned, boot=BOOT,
            kernel_reader='/private/bin/kernel-reader', popen=popen,
            original_type=FakeChild, waitpid=fixture.waitpid,
            selector_factory=lambda: __import__(
                'test_d16_held_writer_sampler_system').FakeSelector(fixture),
            reader=fixture.read,
            set_blocking=lambda fd, value: fixture.blocking_calls.append((fd, value)),
            writer=fixture.write, pause=lambda _seconds: None,
            now_ns=fixture.clock, getpgid=fixture.getpgid, getsid=fixture.getsid,
            recorder=fixture.record, env={'PATH': '/usr/bin'},
            metadata_factory=metadata_factory,
            expected_parent_pid=expected_parent, retain=retained.append)
        fixture.system = system
        fixture.retained = retained
        fixture.query_calls = query_calls
        fixture.deadline = fixture.clock.value + 10**9
        return fixture, system

    def test_actual_path_retains_same_raw_original_and_joins_wait_eof_and_census(self):
        fixture, system = self.make_system()
        result = system._capture(PS, fixture.deadline)

        self.assertEqual(result['stdout'], fixture.ps_bytes())
        self.assertEqual(len(fixture.retained), 1)
        raw = fixture.retained[0]
        acquisition = system.acquisitions[0]
        self.assertIs(acquisition['raw'], raw)
        self.assertIsNotNone(acquisition['wrapper'])
        self.assertEqual(fixture.wait_calls, [(raw.pid, 1)])
        receipt = system.evidence()['originals']['roles']['metadata_1']
        self.assertEqual(receipt['raw_wait'], (raw.pid, 0))
        self.assertEqual(receipt['eof'], {'stdout': True, 'stderr': True})
        self.assertEqual(receipt['census_identity']['identity']['pid'], raw.pid)
        self.assertIsNone(receipt['census_identity']['refusal'])
        self.assertEqual([entry[0] for entry in fixture.query_calls], ['census'])

    def test_kernel_metadata_uses_bsdinfo_query_not_census_query(self):
        fixture, system = self.make_system()
        argv = kernel_argv('/private/bin/kernel-reader')
        result = system._capture(argv, fixture.deadline, b'702\n')

        self.assertTrue(result['stdout'].startswith(b'D16-KERNEL '))
        self.assertEqual([entry[0] for entry in fixture.query_calls], ['bsdinfo'])
        raw = fixture.retained[0]
        receipt = system.evidence()['originals']['roles']['metadata_1']
        self.assertEqual(receipt['raw_wait'], (raw.pid, 0))
        self.assertEqual(receipt['metadata_identity']['identity']['pid'], raw.pid)
        self.assertNotIn('census_identity', receipt)

    def test_interrupted_census_latches_without_polling_or_reacquiring(self):
        fixture, system = self.make_system(interrupt_census=True)

        with self.assertRaises(KeyboardInterrupt):
            system._capture(PS, fixture.deadline)

        self.assertEqual(len(fixture.retained), 1)
        self.assertIs(system.acquisitions[0]['raw'], fixture.retained[0])
        self.assertEqual(fixture.wait_calls, [])
        self.assertTrue(system.blocked)
        with self.assertRaises(KeyboardInterrupt):
            system._capture(PS, fixture.deadline)
        self.assertEqual(len(fixture.popen_calls), 1)


class CensusProviderTests(unittest.TestCase):
    def test_provider_accepts_exact_bounded_scalar_tuple(self):
        row = (17, 3, 503, 0, BOOT, 10, 2, 'live', 2)
        observation = bind_census_provider(lambda _child: row)(object())
        self.assertEqual(type(observation), CensusObservation)
        self.assertEqual(observation, CensusObservation(*row))

    def test_provider_rejects_wrong_shape_field_types_and_long_strings(self):
        bad_rows = (
            (1, 2, 503, 0, BOOT, 10, 2, 'live'),
            (1, 2, True, 0, BOOT, 10, 2, 'live', 2),
            (1, 2, 503, 0, BOOT, 10, 2, 'x' * 65, 2),
            (1, 2, 503, 0, BOOT, 10, 2, 'live', '2'),
        )
        for row in bad_rows:
            with self.subTest(row=row), self.assertRaises(Refusal):
                bind_census_provider(lambda _child, value=row: value)(object())


class ExactNoncreationTransportTests(unittest.TestCase):
    def make_transport(self, kind):
        def popen(*_args, **_kwargs):
            raise AssertionError('noncreation validation must not acquire a child')

        def wait_factory(child):
            return NativeWait(child, original_type=object,
                waitpid=lambda *_args: (0, 0), now_ns=lambda: 1,
                park=lambda _delay: None, recorder=lambda *_args: None)

        options = dict(popen=popen, selector_factory=lambda: object(),
            clock=lambda: 1.0, reader=lambda *_args: b'',
            set_blocking=lambda *_args: None, writer=lambda *_args: 0,
            pause=lambda _delay: None, journal=lambda _row: None,
            raw_sink=None, now_ns=lambda: 1, native_wait_factory=wait_factory)
        config = {'cwd': '/scratch', 'env': {}, 'metadata_argv': []}
        if kind == 'trace':
            return OriginalReceiptTransport(config, **options)
        return OwnedMetadataIdentityTransport(config,
            metadata_query=lambda _child: None, census_query=lambda _child: None,
            expected_parent_pid=1, expected_boot=BOOT,
            prereap_kind='bsdinfo-prereap', **options)

    def test_exact_unused_trace_and_metadata_transports_pass_noncreation_gate(self):
        trace = self.make_transport('trace')
        metadata = self.make_transport('metadata')
        NoCreation._empty_transport(trace)
        NoCreation._empty_transport(metadata)

        metadata._identity_query_active = True
        with self.assertRaises(CustodyError):
            NoCreation._empty_transport(metadata)


if __name__ == '__main__':
    unittest.main()
