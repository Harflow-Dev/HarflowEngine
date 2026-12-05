"""Offline tests for authenticated held-writer metadata readiness binding."""
import hashlib
import unittest
from types import SimpleNamespace
from unittest.mock import patch

from d16_runtime import held_writer_host_connect as host_module
from d16_runtime.held_writer_ready_metadata import ReadyMetadataPorts
from d16_runtime.held_writer_sampler import Sampler
from d16_runtime.held_writer_sampler_system import SamplerSystem
from d16_runtime.held_writer_fresh_admission import FreshAdmission
from d16_runtime.held_writer_host_connect import Sampling, Admission
from d16_runtime.protocol import packed
from d16_runtime.policy import CustodyError
from test_d16_held_writer_checkpoint import BOOT, BASE, INIT, fixture as checkpoint_fixture


class Clock:
    def __init__(self, value=100): self.value = value
    def __call__(self): self.value += 1; return self.value


class ReadyMetadataBindingTests(unittest.TestCase):
    def fixture(self, *, ordinary=None, fresh=None, deadline=50_000_000_000):
        pinned, _ = checkpoint_fixture()
        roles = pinned['roles']
        roles['owner'].update(ppid=1, pgid=roles['owner']['pid'],
                              session=roles['owner']['pid'])
        for name in ('writer', 'fake'):
            roles[name].update(ppid=roles['owner']['pid'], pgid=roles['owner']['pid'],
                               session=roles['owner']['pid'])
        ready = dict(schema='d16-held-ready-v1', case_nonce='f' * 32,
            registered_boot=BOOT, roles=roles, binding=pinned['binding'],
            init_length=len(INIT), baseline=pinned['baseline'])
        ready['sealed_registration_sha256'] = hashlib.sha256(packed(roles)).hexdigest()
        ready_bytes = packed(ready)
        ready_ns = 10_000_000_000
        frame = (f"D16-HELD-READY {'f'*32} {ready_ns} "
                 f"{hashlib.sha256(ready_bytes).hexdigest()}\n").encode()
        snapshot = SimpleNamespace(clean_ready=True, close_started_ns=None,
            close_reason=None, wait_status=None, stdout_eof=False, stderr_eof=False,
            done=False, faults=(), final_frame=None, ready_frame=frame, ready_ns=ready_ns)
        clock = Clock(ready_ns)
        reads, effects = [], []
        callbacks = {'ordinary': ordinary, 'fresh': fresh}
        def ordinary_port(*args):
            if callbacks['ordinary'] is not None:
                return callbacks['ordinary'](*args)
            effects.append(('ordinary', args))
            raise RuntimeError('ordinary sentinel')
        def fresh_port(*args):
            if callbacks['fresh'] is not None:
                return callbacks['fresh'](*args)
            effects.append(('fresh', args))
            raise RuntimeError('fresh sentinel')
        host = host_module.HostConnect(base=BASE, boot=BOOT, nonce='f'*32,
            observer_sha256='b'*64,
            now_ns=clock, keeper_options={'waitpid': lambda pid, flags: (pid, 0)},
            supervisor_identity=dict(pid=800, ppid=1, uid=503, start_seconds=900,
                start_microseconds=1, boot=BOOT, executable='/opt/harflow/ctl'),
            require_raw_fresh_admission=True, sampler_factory=None, admission=None,
            spawn_factory=lambda binding, retain: host_module.SpawnResult('refused', None, True),
            ready_directory_fd=9, recorder_directory_fd=10,
            ready_directory=dict(device=1, inode=11),
            recorder_directory=dict(device=1, inode=12), filesystem=SimpleNamespace(),
            collector_factory=lambda *args: None, park=lambda _seconds: None,
            recorder=lambda *args: None,
            ready_metadata_ports=ReadyMetadataPorts(
                prepare=lambda read, snap, guard, now, limit: self._sampler(
                    host, read, snap, now, ready_bytes, frame, ready_ns, reads, effects),
                ordinary=ordinary_port,
                fresh=fresh_port,
                kernel_reader='/private/kernel-reader',
                executables=(('owner', roles['owner']['executable']),
                    ('writer', roles['writer']['executable']),
                    ('fake', roles['fake']['executable']))))
        host.keeper = SimpleNamespace(snapshot=snapshot)
        host.test_ready_bytes = {'held-ready.json': ready_bytes, 'held-init.raw': INIT}
        host.test_callbacks = callbacks
        return host, snapshot, reads, effects, clock, deadline

    @staticmethod
    def _sampler(host, read, snapshot, now, ready_bytes, frame, ready_ns, reads, effects):
        return Sampler(nonce=host.nonce, boot=host.boot, base=host.base,
            executables={'owner': '/usr/local/bin/harflow-ctl',
                'writer': '/usr/local/bin/harflow-ctl', 'fake': '/usr/local/bin/fake-agent'},
            keeper_snapshot=snapshot, read_named=read,
            layout=lambda path: {'path': path, 'device': 9, 'inode': 70,
                'kind': 'directory' if path.endswith('/state') else 'regular'},
            role_probe=None, checkpoint=lambda *args: None,
            metadata=None, now_ns=now, recorder=host.recorder)

    def install_real_callbacks(self, host, effects):
        def ordinary(sampler, pins, guard, now, limit, retain):
            effects.append(('ordinary', sampler, pins, now, limit))
            system = SamplerSystem(pinned=pins, boot=BOOT,
                kernel_reader='/private/kernel-reader', popen=lambda *a, **k: self.fail('no acquisition'),
                original_type=object, waitpid=lambda *a: self.fail('no wait'),
                selector_factory=object, reader=lambda *a: None,
                set_blocking=lambda *a: None, writer=lambda *a: None, pause=lambda *a: None,
                now_ns=now, getpgid=lambda pid: pid, getsid=lambda pid: pid,
                recorder=host.recorder, env={'PATH': '/usr/bin'}, expected_parent_pid=800,
                retain=retain, metadata_factory=lambda boot, parent: (
                    lambda raw: {}, lambda raw: ()))
            return Sampling(sampler, system)

        def fresh(pins, supervisor, guard, raw_clock, limit, retain):
            effects.append(('fresh', pins, supervisor, raw_clock, limit))
            provider = FreshAdmission(pinned=pins, supervisor=supervisor, boot=BOOT,
                kernel_reader='/private/kernel-reader', popen=lambda *a, **k: self.fail('no acquisition'),
                original_type=object, waitpid=lambda *a: self.fail('no wait'),
                selector_factory=object, reader=lambda *a: None,
                set_blocking=lambda *a: None, writer=lambda *a: None, pause=lambda *a: None,
                now_ns=raw_clock, recorder=host.recorder, env={'PATH': '/usr/bin'},
                metadata_query=lambda raw: {}, census_query=lambda raw: (), retain=retain)
            return Admission(provider, provider.probe)
        host.test_callbacks['ordinary'], host.test_callbacks['fresh'] = ordinary, fresh
        return ordinary, fresh

    def test_no_selected_provider_or_command_before_ready(self):
        host, snapshot, reads, effects, _clock, deadline = self.fixture()
        self.assertIsNone(host.admission)
        self.assertIsNone(host._fresh_provider)
        self.assertFalse(host.sampling_attempted)
        self.assertFalse(host.sampler_settled(deadline))
        self.assertEqual((reads, effects), ([], []))
        with self.assertRaises(CustodyError):
            host.fresh_gate(snapshot, host_module.Ready(snapshot.ready_ns, object()), deadline)
        self.assertEqual(effects, [])

    def test_authenticates_detached_owner_and_retains_failed_ordinary_factory(self):
        host, snapshot, reads, effects, _clock, deadline = self.fixture()
        with patch.object(host_module, 'CaseReader', self._reader_from(host, snapshot, reads)):
            with self.assertRaisesRegex(RuntimeError, 'ordinary sentinel'):
                host.ready(snapshot, deadline)
        self.assertEqual([row[0] for row in reads], ['held-ready.json', 'held-init.raw'])
        self.assertEqual(effects[0][0], 'ordinary')
        self.assertTrue(host.ready_attempted)
        self.assertTrue(host.sampling_attempted)
        self.assertNotIn('sampler', host.factory_returns)
        self.assertIsNotNone(host._ready_metadata.prepared_return)
        self.assertIsNone(host.token)
        self.assertIsNone(host.ready_bytes)
        self.assertFalse(host.sampler_settled(deadline))
        self.assertEqual(host._ready_metadata.prepared_return.pinned['roles']['owner']['ppid'], 1)

    def test_partial_factory_is_one_shot_and_read_deadline_is_fixed(self):
        host, snapshot, reads, effects, clock, deadline = self.fixture(
            ordinary=lambda *args: (_ for _ in ()).throw(ValueError('partial ordinary')))
        with patch.object(host_module, 'CaseReader', self._reader_from(host, snapshot, reads)):
            with self.assertRaisesRegex(ValueError, 'partial ordinary'):
                host.ready(snapshot, deadline)
        self.assertEqual(effects, [])
        self.assertEqual(host.ready_reader.deadline_ns, min(deadline, snapshot.ready_ns + 30_000_000_000))
        self.assertEqual([row[0] for row in reads], ['held-ready.json', 'held-init.raw'])

    def test_expired_or_invalid_ready_deadline_refuses_before_case_reads(self):
        for limit in (10_000_000_000, False, -1):
            with self.subTest(limit=limit):
                host, snapshot, reads, effects, _clock, _deadline = self.fixture(deadline=limit)
                with self.assertRaises(CustodyError):
                    host.ready(snapshot, limit)
                self.assertTrue(host.ready_attempted)
                self.assertEqual(reads, [])
                self.assertEqual(effects, [])
                self.assertIsNone(host.token)

    def test_ordinary_provider_wrong_parent_refuses_ready_without_acceptance(self):
        host, snapshot, reads, effects, _clock, deadline = self.fixture()
        def wrong_parent(sampler, pins, guard, now, limit, retain):
            system = SamplerSystem(pinned=pins, boot=BOOT,
                kernel_reader='/private/kernel-reader', popen=lambda *a, **k: self.fail('no acquisition'),
                original_type=object, waitpid=lambda *a: self.fail('no wait'),
                selector_factory=object, reader=lambda *a: None,
                set_blocking=lambda *a: None, writer=lambda *a: None, pause=lambda *a: None,
                now_ns=now, getpgid=lambda pid: pid, getsid=lambda pid: pid,
                recorder=host.recorder, env={'PATH': '/usr/bin'}, expected_parent_pid=801,
                retain=retain, metadata_factory=lambda boot, parent: (
                    lambda raw: {}, lambda raw: ()))
            return Sampling(sampler, system)
        host.test_callbacks['ordinary'] = wrong_parent
        with patch.object(host_module, 'CaseReader', self._reader_from(host, snapshot, reads)):
            with self.assertRaisesRegex(CustodyError, 'ready ordinary empty scope'):
                host.ready(snapshot, deadline)
        self.assertTrue(host.sampling_attempted)
        self.assertIsNotNone(host.factory_returns['sampler'])
        self.assertIsNone(host.token)
        self.assertIsNone(host.ready_bytes)
        self.assertEqual([row[0] for row in reads], ['held-ready.json', 'held-init.raw'])

    def test_swallowed_latched_interruption_retains_return_before_postcheck(self):
        host, snapshot, reads, effects, _clock, deadline = self.fixture()
        candidate = object()
        interruption = KeyboardInterrupt('setup callback interruption')
        def ordinary(sampler, pins, guard, now, limit, retain):
            try:
                guard.call(lambda: (_ for _ in ()).throw(interruption))
            except KeyboardInterrupt:
                pass
            return candidate
        host.test_callbacks['ordinary'] = ordinary
        with patch.object(host_module, 'CaseReader', self._reader_from(host, snapshot, reads)):
            with self.assertRaises(KeyboardInterrupt) as caught:
                host.ready(snapshot, deadline)
        self.assertIs(caught.exception, interruption)
        self.assertIs(host.factory_returns['sampler'], candidate)
        self.assertIs(host.sampling, candidate)
        self.assertIs(host._ready_metadata.ordinary_return, candidate)
        self.assertIsNone(host.token)
        self.assertIsNone(host.ready_bytes)
        self.assertNotIn('fresh', [scope for scope, *_ in effects])
        self.assertEqual([row[0] for row in reads], ['held-ready.json', 'held-init.raw'])

    def test_partial_fresh_binding_after_ordinary_registration_preserves(self):
        host, snapshot, reads, effects, _clock, deadline = self.fixture()
        self.install_real_callbacks(host, effects)
        candidates = {}
        original_fresh = host.test_callbacks['fresh']
        def partial_fresh(*args):
            admission = original_fresh(*args)
            provider = admission.registry
            provider._options['selector_factory'] = lambda: (_ for _ in ()).throw(
                RuntimeError('fresh bind selector refusal'))
            candidates['admission'] = admission
            return admission
        host.test_callbacks['fresh'] = partial_fresh
        with patch.object(host_module, 'CaseReader', self._reader_from(host, snapshot, reads)):
            with self.assertRaisesRegex(RuntimeError, 'fresh bind selector refusal'):
                host.ready(snapshot, deadline)
        self.assertIsNotNone(host.sampling)
        self.assertEqual(host.factory_returns['sampler'], host.sampling)
        self.assertTrue(host._ready_metadata.fresh_attempted)
        self.assertIs(host.factory_returns['fresh'], candidates['admission'])
        self.assertIs(host._ready_metadata.fresh_return, candidates['admission'])
        self.assertIsNotNone(candidates['admission'].registry._host_binding)
        self.assertIsNone(host.admission)
        self.assertIsNone(host.token)
        self.assertIsNone(host.ready_bytes)
        self.assertEqual([row[0] for row in reads], ['held-ready.json', 'held-init.raw'])

    def test_selected_retention_rosters_require_exact_originals_in_both_scopes(self):
        host, snapshot, reads, effects, _clock, deadline = self.fixture()
        self.install_real_callbacks(host, effects)
        with patch.object(host_module, 'CaseReader', self._reader_from(host, snapshot, reads)):
            host.ready(snapshot, deadline)
        system, fresh = host.sampling.registry, host.admission.registry
        system.custody_settled = lambda: True
        fresh.custody_settled = lambda: True
        sample_raw, fresh_raw = object(), object()
        host.retained_scopes['sampler'][:] = [sample_raw]
        host.retained_scopes['fresh'][:] = [fresh_raw]
        system.acquisitions[:] = [dict(raw=sample_raw)]
        fresh.acquisitions[:] = [dict(raw=fresh_raw)]
        self.assertTrue(host._ready_metadata.settled())

        cases = (
            ([sample_raw], [], [dict(raw=sample_raw)], [dict(raw=fresh_raw)]),
            ([sample_raw, sample_raw], [fresh_raw],
                [dict(raw=sample_raw), dict(raw=sample_raw)], [dict(raw=fresh_raw)]),
            ([sample_raw], [fresh_raw], [dict(raw=object())], [dict(raw=fresh_raw)]),
            ([sample_raw], [sample_raw], [dict(raw=sample_raw)], [dict(raw=sample_raw)]),
        )
        for sample_scope, fresh_scope, sample_acquired, fresh_acquired in cases:
            with self.subTest(sample_scope=sample_scope, fresh_scope=fresh_scope):
                host.retained_scopes['sampler'][:] = sample_scope
                host.retained_scopes['fresh'][:] = fresh_scope
                system.acquisitions[:] = sample_acquired
                fresh.acquisitions[:] = fresh_acquired
                self.assertFalse(host._ready_metadata.settled())

    def test_selected_provider_registry_alias_is_rejected(self):
        host, snapshot, reads, effects, _clock, deadline = self.fixture()
        self.install_real_callbacks(host, effects)
        with patch.object(host_module, 'CaseReader', self._reader_from(host, snapshot, reads)):
            host.ready(snapshot, deadline)
        fresh = host.admission.registry
        original_registry, original_transport = fresh.registry, fresh.transport
        fresh.registry = fresh.transport = host.sampling.registry._io
        with self.assertRaisesRegex(CustodyError, 'ready metadata binding changed'):
            host._ready_metadata.check()
        fresh.registry, fresh.transport = original_registry, original_transport

    def test_real_original_providers_bind_only_after_authenticated_ready(self):
        host, snapshot, reads, effects, _clock, deadline = self.fixture()
        self.install_real_callbacks(host, effects)
        with patch.object(host_module, 'CaseReader', self._reader_from(host, snapshot, reads)):
            ready = host.ready(snapshot, deadline)
        self.assertIs(host.token, ready.admission)
        self.assertEqual([row[0] for row in reads], ['held-ready.json', 'held-init.raw'])
        self.assertEqual([row[0] for row in effects], ['ordinary', 'fresh'])
        self.assertIs(host.sampling.sampler.now_ns, host.now_ns)
        self.assertIs(host.sampling.registry.now_ns, host.now_ns)
        self.assertIs(host.admission.registry.now_ns, host.keeper_now_ns)
        self.assertIs(host.sampling.sampler.role_probe.__self__, host.sampling.registry)
        self.assertIs(host.sampling.sampler.metadata.__self__, host.sampling.registry)
        self.assertIs(host.admission.probe.__self__, host.admission.registry)
        self.assertEqual(host.sampling.sampler.pinned['roles']['owner']['ppid'], 1)
        self.assertTrue(host._ready_metadata.settled())

        original_sample = host.sampling.sampler.sample
        original_probe = host.sampling.sampler.role_probe
        original_kernel = host.sampling.registry.kernel
        host.sampling.sampler.role_probe = lambda *args: None
        with self.assertRaisesRegex(CustodyError, 'ready metadata binding changed'):
            host.sample(ready, deadline)
        host.sampling.sampler.role_probe = original_probe
        host.sampling.registry.kernel = ('/usr/bin/false',)
        with self.assertRaisesRegex(CustodyError, 'ready metadata custody scope changed'):
            host._ready_metadata.check()
        host.sampling.registry.kernel = original_kernel
        host.sampling.sampler.sample = original_sample
        self.assertTrue(all(row[2] <= host.ready_reader.deadline_ns for row in reads))
        with self.assertRaises(CustodyError):
            host.ready(snapshot, deadline)
        self.assertEqual([row[0] for row in reads], ['held-ready.json', 'held-init.raw'])

    @staticmethod
    def _reader_from(host, snapshot, reads):
        # The selected preparation callback uses HostConnect.ready's read port;
        # the production CaseReader boundary is replaced with a fixed-name fake.
        class Reader:
            def __init__(self, _fd, *, expected_directory, deadline_ns, filesystem, now_ns, recorder):
                self.deadline_ns, self.now_ns = deadline_ns, now_ns
            def __call__(self, name, cap):
                reads.append((name, cap, self.now_ns()))
                data = host.test_ready_bytes[name]
                return dict(data=data, device=9, inode=100 if name.endswith('.json') else 90,
                            kind='regular')
        return Reader
