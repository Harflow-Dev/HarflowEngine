"""Fake-only canonical tests for committed held-writer sampler evidence."""
import unittest
from copy import deepcopy
import tempfile
from types import SimpleNamespace

from d16_runtime import held_writer_committed_sampler_artifact as artifact
from d16_runtime.held_writer_committed_sampler_registry import Pins
from d16_runtime.held_writer_host_connect import Admission
from d16_runtime.held_writer_fresh_admission import FreshAdmission
from d16_runtime.held_writer_host_connect import Sampling
from d16_runtime.held_writer_sampler import Sampler
from d16_runtime.held_writer_supervisor import Outcome, Supervisor
from d16_runtime.held_writer_committed_sampler_producer import produce
from d16_runtime.policy import CustodyError
import test_d16_held_writer_committed_sampler as committed_sampler_tests
import test_d16_held_writer_fresh_admission as fresh_admission_tests
import test_d16_held_writer_host_connect as host_connect_tests
import test_d16_held_writer_actual_originals_sampler as actual_sampler_tests
import test_d16_held_writer_committed_sample_capture as sample_capture_tests


class CommittedSamplerArtifactTests(unittest.TestCase):
    def make_case(self):
        fixture, system, pins = committed_sampler_tests.CommittedSamplerTests().make_system()
        role = fixture.pinned['roles']['owner']
        system.role_probe('owner', role['pid'], fixture.deadline)
        ordinary_source = dict(factory_attempted=True, factory_returned=True,
            registry_bound=True, retained_originals=tuple(
                row.pid for row in system._io.retained_originals.values()))
        ordinary = dict(evidence=system.evidence(),
            transcript=system.retained_transcript(), source=ordinary_source)

        supervisor = dict(pid=700, ppid=1, uid=503, pgid=700, session=700,
            executable='/usr/bin/python3.13', boot=fixture.system.boot,
            start_seconds=2000, start_microseconds=1)
        fresh_builder = fresh_admission_tests.FreshAdmissionTests()
        provider, _pinned, _supervisor, _ports = fresh_builder.make_provider(
            pinned=fixture.pinned, supervisor=supervisor, boot=fixture.system.boot,
            now_ns=fixture.clock, kernel_reader=pins.kernel_reader)
        provider._options['boot'] = fixture.system.boot
        host = host_connect_tests.HostConnectTests().make_host(base=fixture.pinned['base'],
            boot=fixture.system.boot, supervisor_identity=supervisor,
            now_ns=fixture.clock,
            admission=Admission(provider, provider.probe),
            require_raw_fresh_admission=True)
        fresh_source = dict(gate_attempted=False, provider_used=False,
            registry_bound=True, retained_originals=())
        fresh = dict(evidence=provider.evidence(),
            raw_streams={key: bytes(value) for key, value in provider.registry.raw.items()},
            inputs=dict(provider.inputs), source=fresh_source)

        checkpoint_pins = dict(fixture.pinned)
        binding = artifact.Binding(packet='a'*64, lane_nonce='b'*32,
            attempt=fixture.pinned['binding']['attempt'], boot=fixture.system.boot,
            case_nonce=host.nonce)
        sampler = object.__new__(Sampler)
        sampler.now_ns, sampler.ready_ns = host.now_ns, pins.start_ns
        sampler.role_probe, sampler.metadata = system.role_probe, system.metadata
        sampler.pinned = fixture.pinned
        system.now_ns = host.now_ns
        host.sampling = Sampling(sampler, system)
        host.sampling_attempted = True
        host.factory_returns['sampler'] = host.sampling
        host.retained_scopes['sampler'] = [entry['raw'] for entry in system.acquisitions]
        host.ready_bytes, host.final_decoded = b'ready-frame', object()
        host.keeper = SimpleNamespace(snapshot=SimpleNamespace(ready_ns=pins.start_ns))
        host.final_snapshot = host.keeper.snapshot
        original = object()
        host.original = original
        supervisor_obj = Supervisor(host.ports(), spec_path=host.base,
            expected_parent=supervisor, expected_boot=host.boot,
            expected_groups={'gid': 503, 'egid': 503, 'supplementary': ()},
            nonce=host.nonce)
        supervisor_obj.original, supervisor_obj.keeper = original, host.keeper
        supervisor_obj.deadline = pins.deadline_ns
        outcome = Outcome('adverse_settled', (), original, (), host.keeper,
            False, pins.deadline_ns)
        supervisor_obj._returned_outcome = outcome
        context = dict(host=host, supervisor=supervisor_obj, outcome=outcome,
                       sampler=sampler, provider=provider, system=system, fixture=fixture)
        return binding, pins, checkpoint_pins, ordinary, fresh, context

    def encode(self, case):
        binding, _pins, _checkpoint_pins, ordinary, fresh, _context = case
        return artifact.encode_document(binding=binding, disposition=81,
            ordinary=ordinary, fresh=fresh, checkpoints=[])

    def decode(self, case, raw=None, **overrides):
        binding, pins, checkpoint_pins, _ordinary, _fresh, _context = case
        args = dict(binding=binding, pins=pins, checkpoint_pins=checkpoint_pins,
                    settled_status=81)
        args.update(overrides)
        return artifact.decode(self.encode(case) if raw is None else raw, **args)

    def test_bound_unused_fresh_is_created_and_bound_by_actual_host_constructor(self):
        case = self.make_case()
        result = self.decode(case)
        self.assertEqual(result.fresh.namespace, 'fresh-bound-unused-81')

    def test_producer_uses_original_registry_methods_provider_and_shared_clock(self):
        case = self.make_case()
        binding, pins, checkpoint_pins, _ordinary, _fresh, context = case
        raw = produce(context['host'], context['supervisor'], context['outcome'],
            binding=binding, pins=pins, checkpoint_pins=checkpoint_pins)
        decoded = artifact.decode(raw, binding=binding, pins=pins,
            checkpoint_pins=checkpoint_pins, settled_status=81)

        sampler, system = context['sampler'], context['host'].sampling.registry
        host = context['host']
        original_probe, original_metadata, original_clock = (
            sampler.role_probe, sampler.metadata, sampler.now_ns)
        original_admission = host.admission
        try:
            sampler.role_probe = lambda *_args: None
            with self.assertRaises(CustodyError):
                produce(context['host'], context['supervisor'], context['outcome'],
                    binding=binding, pins=pins, checkpoint_pins=checkpoint_pins)
            sampler.role_probe = system.role_probe
            sampler.metadata = lambda *_args: None
            with self.assertRaises(CustodyError):
                produce(context['host'], context['supervisor'], context['outcome'],
                    binding=binding, pins=pins, checkpoint_pins=checkpoint_pins)
            sampler.metadata = system.metadata
            sampler.now_ns = lambda: original_clock()
            with self.assertRaises(CustodyError):
                produce(context['host'], context['supervisor'], context['outcome'],
                    binding=binding, pins=pins, checkpoint_pins=checkpoint_pins)
            sampler.now_ns = original_clock
            host.admission = Admission(context['provider'], lambda *_args: {})
            with self.assertRaises(CustodyError):
                produce(context['host'], context['supervisor'], context['outcome'],
                    binding=binding, pins=pins, checkpoint_pins=checkpoint_pins)
            host.admission = original_admission
            for name, replacement in (('now_ns', lambda: 1), ('registry', system._io)):
                original = getattr(context['provider'], name)
                setattr(context['provider'], name, replacement)
                with self.assertRaises(CustodyError):
                    produce(context['host'], context['supervisor'], context['outcome'],
                        binding=binding, pins=pins, checkpoint_pins=checkpoint_pins)
                setattr(context['provider'], name, original)
        finally:
            sampler.role_probe, sampler.metadata, sampler.now_ns = (
                original_probe, original_metadata, original_clock)
            host.admission = original_admission

    def _bind_sample_filesystem(self, target_fixture, target_system, pinned, capture):
        target_fixture.pinned = pinned
        target_fixture.system = target_system
        target_system.pinned = pinned
        target_system.output = (pinned['state_root']+'/private-payload/'+
            pinned['binding']['generation']+'/'+pinned['binding']['task']+
            '/'+pinned['binding']['attempt']+'/stdout.raw')
        target_system.lsof = ('/usr/sbin/lsof', '-a', '-p', str(pinned['roles']['writer']['pid']),
            '-F0pfaDin', '-nP', '--', target_system.output)
        target_system._io.config['metadata_argv'] = (
            tuple(__import__('d16_runtime.pid_trace_observer', fromlist=['PS']).PS), target_system.lsof)
        target_system.allowed_pids = {1, *(row['pid'] for row in pinned['roles'].values())}
        original_payload, descriptor = target_fixture.payload, capture['stdout_descriptor']
        def payload(child):
            if child.argv == target_system.lsof:
                return (f"p{pinned['roles']['writer']['pid']}\0\n"
                    f"f{descriptor['fd']}\0a{descriptor['access']}\0D{descriptor['device']:#x}\0"
                    f"i{descriptor['inode']}\0n{target_system.output}\0\n").encode()
            return original_payload(child)
        target_fixture.payload = payload

    def _checkpoint_fixture(self, fixture):
        with tempfile.TemporaryDirectory() as directory:
            checkpoint_pins, capture = sample_capture_tests.sample(directory)
        checkpoint_pins['roles'] = deepcopy(fixture.pinned['roles'])
        checkpoint_pins['base'], checkpoint_pins['state_root'] = (
            fixture.pinned['base'], fixture.pinned['state_root'])
        for role_name in ('owner', 'fake'):
            role = checkpoint_pins['roles'][role_name]
            capture['checkpoint'][role_name] = __import__(
                'd16_runtime.policy', fromlist=['Identity']).Identity(role['pid'],
                role['start_seconds'], role['start_microseconds'], role['boot'])
        capture['writer_before'] = {**checkpoint_pins['roles']['writer'], 'zombie': False}
        capture['writer_after'] = dict(capture['writer_before'])
        for suffix in ('before', 'after'):
            capture['root_'+suffix]['path'] = checkpoint_pins['state_root']
            capture['marker_'+suffix]['path'] = checkpoint_pins['state_root']+'/store.identity'
        return checkpoint_pins, capture

    def _ordinary_samples(self, fixture, system):
        for _ in range(2):
            for name, role in fixture.pinned['roles'].items():
                system.role_probe(name, role['pid'], fixture.deadline)
            system.metadata(system.lsof, fixture.deadline)
            for name, role in fixture.pinned['roles'].items():
                system.role_probe(name, role['pid'], fixture.deadline)
        evidence, transcript = system.evidence(), system.retained_transcript()
        return dict(evidence=evidence, transcript=transcript,
            source=dict(factory_attempted=True, factory_returned=True,
                registry_bound=True, retained_originals=tuple(
                    row.pid for row in system._io.retained_originals.values())))

    def _fresh_section(self, fixture, pins, checkpoint_pins, capture):
        fresh_fixture, fresh_system = actual_sampler_tests.ActualOriginalSamplerTests().make_system()
        self._bind_sample_filesystem(fresh_fixture, fresh_system, checkpoint_pins, capture)
        original_popen = fresh_fixture.popen
        fresh_fixture.popen = lambda *args, **kwargs: self._offset_child(
            original_popen(*args, **kwargs), 1000)
        supervisor = dict(pins.supervisor)
        supervisor_pid = supervisor['pid']
        fresh_system.allowed_pids.add(supervisor_pid)
        old_kernel, old_ps = fresh_fixture.kernel_bytes, fresh_fixture.ps_bytes
        def kernel_bytes(pid):
            if pid != supervisor_pid: return old_kernel(pid)
            row = dict(pid=pid, parent=1, uid=503, status=2,
                start_seconds=supervisor['start_seconds'],
                start_microseconds=supervisor['start_microseconds'], boot=pins.boot)
            return b'D16-KERNEL ' + __import__('json').dumps(row,
                separators=(',', ':')).encode() + b'\n'
        fresh_fixture.kernel_bytes = kernel_bytes
        fresh_fixture.ps_bytes = lambda: old_ps() + (
            f"{supervisor_pid} 1 503 {supervisor['executable']}\n").encode()
        phases = (checkpoint_pins['roles']['writer'], supervisor, None,
                  checkpoint_pins['roles']['writer'], supervisor)
        fresh_inputs = {}
        for index, subject in enumerate(phases, 1):
            if subject is None:
                fresh_system._capture(tuple(__import__(
                    'd16_runtime.pid_trace_observer', fromlist=['PS']).PS), fixture.deadline)
            else:
                data = f"{subject['pid']}\n".encode()
                fresh_inputs[f'metadata_{index}'] = data
                fresh_system._capture(fresh_system.kernel, fixture.deadline, data)
        fresh_evidence = fresh_system.evidence()
        fresh_transcript = fresh_system.retained_transcript()
        fresh_originals = tuple(row.pid for row in fresh_system._io.retained_originals.values())
        return dict(evidence=fresh_evidence, raw_streams=fresh_transcript['raw_streams'],
            inputs=fresh_inputs, source=dict(gate_attempted=True, provider_used=True,
                registry_bound=True, retained_originals=fresh_originals))

    def _healthy_80(self):
        fixture, system, initial_pins = committed_sampler_tests.CommittedSamplerTests().make_system()
        checkpoint_pins, capture = self._checkpoint_fixture(fixture)
        self._bind_sample_filesystem(fixture, system, checkpoint_pins, capture)
        pins = Pins(initial_pins.kernel_reader, initial_pins.supervisor,
            tuple((name, tuple(row.items())) for name, row in checkpoint_pins['roles'].items()),
            initial_pins.boot, initial_pins.start_ns, initial_pins.deadline_ns, system.lsof)
        system.boot = pins.boot
        binding = artifact.Binding(packet='a'*64, lane_nonce='b'*32,
            attempt='d'*32, boot=system.boot, case_nonce='c'*32)
        ordinary = self._ordinary_samples(fixture, system)
        fresh = self._fresh_section(fixture, pins, checkpoint_pins, capture)
        return dict(binding=binding, pins=pins, checkpoint_pins=checkpoint_pins,
            ordinary=ordinary, fresh=fresh, captures=self._wire_captures(
                ordinary, pins, checkpoint_pins, capture))

    def _wire_captures(self, ordinary, pins, checkpoint_pins, capture):
        task_attempt = checkpoint_pins['binding']['attempt']
        from d16_runtime.held_writer_sampler import parse_lsof
        samples = []
        for index in range(2):
            ordinals = set(range(index*7+1, index*7+8))
            rows = [row for row in ordinary['transcript']['requests'] if row['operation'] in ordinals]
            evidence, transcript = ordinary['evidence'], ordinary['transcript']
            stamps = [stamp for row in rows for stamp in (
                evidence['records'][row['role']]['wait_ns'],
                *evidence['records'][row['role']]['eof_ns'].values(),
                evidence['originals']['roles'][row['role']]['wait_ns'],
                *evidence['originals']['roles'][row['role']]['eof_ns'].values())]
            stamps += [row['observed_ns'] for row in transcript['native_records']
                       if row['operation'] in ordinals]
            descriptor = parse_lsof(transcript['raw_streams'][
                next(row for row in rows if row['stage'] == 'lsof')['role']+'_stdout'],
                dict(dict(pins.roles)['writer'])['pid'])
            current = deepcopy(capture)
            current['stdout_descriptor'] = descriptor
            current['start_ns'], current['end_ns'] = min(stamps)-1, max(stamps)+1
            current['checkpoint']['observed_at'] = (current['start_ns']+current['end_ns'])/2/1e9
            samples.append(sample_capture_tests.codec.encode(current,
                pinned=checkpoint_pins).decode('ascii'))
        return samples

    @staticmethod
    def _encode_healthy(case, *, ordinary=None, captures=None, pins=None):
        return artifact.encode_document(binding=case['binding'], disposition=80,
            ordinary=case['ordinary'] if ordinary is None else ordinary,
            fresh=case['fresh'], checkpoints=case['captures'] if captures is None else captures)

    @staticmethod
    def _decode_healthy(case, raw, *, binding=None, checkpoint_pins=None, pins=None):
        return artifact.decode(raw, binding=case['binding'] if binding is None else binding,
            pins=case['pins'] if pins is None else pins,
            checkpoint_pins=case['checkpoint_pins'] if checkpoint_pins is None else checkpoint_pins,
            settled_status=80)

    def test_completed_samples_bind_packet_and_task_attempts_independently(self):
        case = self._healthy_80()
        self.assertNotEqual(case['binding'].attempt, case['checkpoint_pins']['binding']['attempt'])
        result = self._decode_healthy(case, self._encode_healthy(case))
        self.assertEqual(len(result.checkpoints), 2)
        changed = artifact.Binding(case['binding'].packet, case['binding'].lane_nonce,
            'f'*32, case['binding'].boot, case['binding'].case_nonce)
        with self.assertRaises(CustodyError):
            self._decode_healthy(case, self._encode_healthy(case), binding=changed)
        task_pins = deepcopy(case['checkpoint_pins'])
        task_pins['binding']['attempt'] = 'f'*32
        with self.assertRaises(CustodyError):
            self._decode_healthy(case, self._encode_healthy(case), checkpoint_pins=task_pins)

    def test_lsof_descriptor_and_overlapping_checkpoint_capture_refuse(self):
        case = self._healthy_80()
        captures = [sample_capture_tests.codec.decode(raw.encode('ascii'), pinned=case['checkpoint_pins']).capture
                    for raw in case['captures']]
        captures[0]['stdout_descriptor']['fd'] += 1
        wires = [sample_capture_tests.codec.encode(value, pinned=case['checkpoint_pins']).decode('ascii')
                 for value in captures]
        with self.assertRaisesRegex(CustodyError, 'checkpoint_lsof_agreement'):
            self._decode_healthy(case, self._encode_healthy(case, captures=wires))
        captures = [sample_capture_tests.codec.decode(raw.encode('ascii'), pinned=case['checkpoint_pins']).capture
                    for raw in case['captures']]
        captures[1]['start_ns'] = captures[0]['end_ns']
        captures[1]['checkpoint']['observed_at'] = (captures[1]['start_ns']+
            captures[1]['end_ns'])/2/1e9
        wires = [sample_capture_tests.codec.encode(value, pinned=case['checkpoint_pins']).decode('ascii')
                 for value in captures]
        with self.assertRaisesRegex(CustodyError, 'capture_order'):
            self._decode_healthy(case, self._encode_healthy(case, captures=wires))

    def test_completed_capture_requires_all_sample_commands_within_window(self):
        case = self._healthy_80()
        captures = [sample_capture_tests.codec.decode(raw.encode('ascii'), pinned=case['checkpoint_pins']).capture
                    for raw in case['captures']]
        low = min(record['wait_ns'] for record in case['ordinary']['evidence']['records'].values())
        captures[0]['start_ns'] = low + 1
        captures[0]['checkpoint']['observed_at'] = (captures[0]['start_ns']+
            captures[0]['end_ns'])/2/1e9
        wires = [sample_capture_tests.codec.encode(value, pinned=case['checkpoint_pins']).decode('ascii')
                 for value in captures]
        with self.assertRaisesRegex(CustodyError, 'sample_command_clock'):
            self._decode_healthy(case, self._encode_healthy(case, captures=wires))

    def test_uncertain_terminal_prefix_settles_only_without_completed_samples(self):
        case = self._healthy_80()
        uncertain = deepcopy(case['ordinary'])
        uncertain['transcript']['operations'][-1]['status'] = 'uncertain'
        no_capture = artifact.encode_document(binding=case['binding'], disposition=81,
            ordinary=uncertain, fresh=case['fresh'], checkpoints=[])
        result = artifact.decode(no_capture, binding=case['binding'], pins=case['pins'],
            checkpoint_pins=case['checkpoint_pins'], settled_status=81)
        self.assertEqual(result.ordinary.namespace, 'ordinary-prefix-81')
        claimed = artifact.encode_document(binding=case['binding'], disposition=81,
            ordinary=uncertain, fresh=case['fresh'], checkpoints=case['captures'])
        with self.assertRaises(CustodyError):
            artifact.decode(claimed, binding=case['binding'], pins=case['pins'],
                checkpoint_pins=case['checkpoint_pins'], settled_status=81)

    def test_checkpoint_ready_window_caps_pre_sample_capture(self):
        case = self._healthy_80()
        captures = [sample_capture_tests.codec.decode(raw.encode('ascii'), pinned=case['checkpoint_pins']).capture
                    for raw in case['captures']]
        captures[0]['end_ns'] = captures[0]['start_ns'] + 30*1_000_000_000 + 1
        captures[0]['checkpoint']['observed_at'] = (captures[0]['start_ns']+
            captures[0]['end_ns'])/2/1e9
        captures[1]['start_ns'] = captures[0]['end_ns'] + 1
        captures[1]['end_ns'] = captures[1]['start_ns'] + 1000
        captures[1]['checkpoint']['observed_at'] = (captures[1]['start_ns']+
            captures[1]['end_ns'])/2/1e9
        wires = [sample_capture_tests.codec.encode(value, pinned=case['checkpoint_pins']).decode('ascii')
                 for value in captures]
        wider = Pins(case['pins'].kernel_reader, case['pins'].supervisor, case['pins'].roles,
            case['pins'].boot, case['pins'].start_ns, case['pins'].start_ns+70*1_000_000_000,
            case['pins'].lsof_argv)
        with self.assertRaisesRegex(CustodyError, 'capture_admission_timing'):
            self._decode_healthy(case, self._encode_healthy(case, captures=wires), pins=wider)

    @staticmethod
    def _offset_child(child, offset):
        child.pid += offset
        return child

    def test_rejects_artifact_binding_role_and_status_substitution(self):
        case = self.make_case()
        binding, pins, checkpoint_pins, *_ = case
        changed_binding = artifact.Binding(binding.packet, binding.lane_nonce,
            binding.attempt, binding.boot, 'd'*32)
        other_roles = deepcopy(checkpoint_pins)
        other_roles['roles']['writer']['pid'] += 1
        for kwargs in (
            dict(binding=changed_binding),
            dict(pins=Pins(pins.kernel_reader, pins.supervisor,
                tuple((name, tuple((key, value + 1 if key == 'pid' else value)
                    for key, value in row)) if name == 'writer' else (name, row)
                    for name, row in pins.roles), pins.boot, pins.start_ns,
                pins.deadline_ns, pins.lsof_argv)),
            dict(checkpoint_pins=other_roles),
            dict(settled_status=80),
            dict(settled_status=82),
        ):
            with self.subTest(kwargs=tuple(kwargs)), self.assertRaises(CustodyError):
                self.decode(case, **kwargs)

    def test_rejects_duplicate_noncanonical_malformed_and_oversized_bytes(self):
        case = self.make_case()
        raw = self.encode(case)
        malformed = (
            raw[:-1] + b',"schema":"d16-held-sampler-evidence-v1"}',
            raw + b' ',
            raw.replace(b'"disposition":81', b'"disposition":true', 1),
            b'[]',
            b' ' * (artifact.CAP + 1),
        )
        for value in malformed:
            with self.subTest(length=len(value)), self.assertRaises(CustodyError):
                self.decode(case, raw=value)

    def test_rejects_bound_unused_source_drift_and_raw_stream_disagreement(self):
        case = self.make_case()
        binding, _pins, _checkpoint_pins, ordinary, fresh, _context = case
        self.assertIsNotNone(fresh['evidence'])
        mutations = (lambda value: value['source'].update(provider_used=True),
            lambda value: value['raw_streams'].update(metadata_1_stdout=b'foreign'),
            lambda value: value['source'].update(registry_bound=False),
            lambda value: value['source'].update(retained_originals=(900,)))
        for mutate in mutations:
            changed_fresh = deepcopy(fresh)
            mutate(changed_fresh)
            with self.assertRaises(CustodyError):
                self.decode((binding, case[1], case[2], ordinary, changed_fresh, case[5]))

if __name__ == '__main__':
    unittest.main()
