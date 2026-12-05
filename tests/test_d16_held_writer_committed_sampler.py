"""Offline checks for committed sampler registry replay and 81-only prefixes."""
import unittest
from copy import deepcopy

from d16_runtime.held_writer_committed_sampler import (
    verify_adverse_fresh, verify_adverse_ordinary, verify_fresh, verify_ordinary,
)
from d16_runtime.held_writer_committed_sampler_registry import Pins
from d16_runtime.pid_trace_observer import PS
from d16_runtime.policy import CustodyError
from d16_runtime.pid_trace_host import Refusal
from test_d16_held_writer_actual_originals_sampler import ActualOriginalSamplerTests


class CommittedSamplerTests(unittest.TestCase):
    def make_system(self):
        fixture, system = ActualOriginalSamplerTests().make_system()
        fixture.deadline = fixture.clock.value + 1_000_000_000
        supervisor = dict(pid=700, ppid=1, uid=503, pgid=700, session=700,
            executable='/usr/bin/python3.13', boot=fixture.system.boot,
            start_seconds=2000, start_microseconds=1)
        roles = tuple((name, tuple(row.items()))
                      for name, row in fixture.pinned['roles'].items())
        pins = Pins('/private/bin/kernel-reader', tuple(supervisor.items()), roles,
                    system.boot, 1_000_000_000, fixture.deadline, system.lsof)
        return fixture, system, pins

    def test_actual_ordinary_registry_replays_repeated_roles_and_lsof(self):
        fixture, system, pins = self.make_system()
        for name, role in fixture.pinned['roles'].items():
            system.role_probe(name, role['pid'], fixture.deadline)
        system.metadata(system.lsof, fixture.deadline)
        for name, role in fixture.pinned['roles'].items():
            system.role_probe(name, role['pid'], fixture.deadline)

        transcript = system.retained_transcript()
        evidence = system.evidence()
        verified = verify_ordinary(evidence, transcript, pins=pins)

        self.assertEqual(verified.namespace, 'ordinary')
        self.assertEqual(verified.serial_count, 19)
        self.assertEqual(len(verified.observations), 7)
        self.assertEqual([item[1] for item in verified.observations if item[0] == 'role'],
                         ['owner', 'writer', 'fake', 'owner', 'writer', 'fake'])
        self.assertEqual(sum(item[0] == 'lsof' for item in verified.observations), 1)

        transposed = deepcopy(transcript)
        transposed['requests'][0]['serial'], transposed['requests'][1]['serial'] = (
            transposed['requests'][1]['serial'], transposed['requests'][0]['serial'])
        with self.assertRaises(CustodyError):
            verify_ordinary(evidence, transposed, pins=pins)
        changed_native = deepcopy(transcript)
        changed_native['native_records'][0]['pid'] += 1
        with self.assertRaises(CustodyError):
            verify_ordinary(evidence, changed_native, pins=pins)
        changed_timing = deepcopy(transcript)
        changed_timing['native_records'][0]['observed_ns'] = pins.deadline_ns
        with self.assertRaises(CustodyError):
            verify_ordinary(evidence, changed_timing, pins=pins)

    @staticmethod
    def swap_fresh_serials(evidence, raw_streams, first, second):
        result = deepcopy(evidence)
        raw = deepcopy(raw_streams)
        names = (f'metadata_{first}', f'metadata_{second}')
        for mapping in (result['records'], result['originals']['roles']):
            mapping[names[0]], mapping[names[1]] = mapping[names[1]], mapping[names[0]]
        result['acquisitions'][first-1], result['acquisitions'][second-1] = (
            result['acquisitions'][second-1], result['acquisitions'][first-1])
        for suffix in ('stdout', 'stderr'):
            a, b = names[0]+'_'+suffix, names[1]+'_'+suffix
            raw[a], raw[b] = raw[b], raw[a]
            result['lengths'][a], result['lengths'][b] = result['lengths'][b], result['lengths'][a]
            result['sha256'][a], result['sha256'][b] = result['sha256'][b], result['sha256'][a]
        return result, raw

    def test_actual_fresh_registry_requires_separate_five_command_admission(self):
        fixture, system, pins = self.make_system()
        supervisor_pin = dict(pins.supervisor)
        supervisor_pid = supervisor_pin['pid']
        # The fixture's ordinary allowlist covers product roles. Add its
        # independently pinned parent only for this fresh-registry fixture.
        system.allowed_pids.add(supervisor_pid)
        original_kernel_bytes = fixture.kernel_bytes
        def kernel_bytes(pid):
            if pid == supervisor_pid:
                row = dict(pid=supervisor_pid, parent=1, uid=503, status=2,
                           start_seconds=2000, start_microseconds=1, boot=system.boot)
                import json
                return b'D16-KERNEL ' + json.dumps(row, separators=(',', ':')).encode() + b'\n'
            return original_kernel_bytes(pid)
        fixture.kernel_bytes = kernel_bytes
        original_ps_bytes = fixture.ps_bytes
        fixture.ps_bytes = lambda: original_ps_bytes() + (
            f'{supervisor_pid} 1 503 /usr/bin/python3.13\n').encode()

        phases = (fixture.pinned['roles']['writer'], supervisor_pin, None,
                  fixture.pinned['roles']['writer'], supervisor_pin)
        inputs = {}
        for index, subject in enumerate(phases, 1):
            if subject is None:
                system._capture(tuple(PS), fixture.deadline)
            else:
                data = f"{subject['pid']}\n".encode()
                inputs[f'metadata_{index}'] = data
                system._capture(system.kernel, fixture.deadline, data)

        result = verify_fresh(system.evidence(),
                              system.retained_transcript()['raw_streams'], inputs,
                              pins=pins)

        self.assertEqual(result.namespace, 'fresh')
        self.assertEqual(result.serial_count, 5)
        self.assertEqual(result.originals, (800, 801, 802, 803, 804))

        # Serial 1 and 4 repeat the same writer request. Swap their complete
        # registry, receipt, acquisition, raw bytes, lengths, and hashes so
        # request content still matches; chronology must still reject it.
        swapped_evidence, swapped_raw = self.swap_fresh_serials(
            system.evidence(), system.retained_transcript()['raw_streams'], 1, 4)
        with self.assertRaises(CustodyError):
            verify_fresh(swapped_evidence, swapped_raw, inputs, pins=pins)

    def test_known_unstarted_is_distinct_from_unknown_partial_admission(self):
        _fixture, _system, pins = self.make_system()
        empty = dict(operations=[], requests=[], native_records=[], raw_streams={})
        known = dict(gate_attempted=False, provider_used=False, registry_bound=False,
                     retained_originals=())
        fresh = verify_adverse_fresh(None, {}, {}, pins=pins, source=known)
        ordinary = verify_adverse_ordinary(None, empty, pins=pins,
            source=dict(factory_attempted=False, factory_returned=False,
                        registry_bound=False, retained_originals=()))
        self.assertEqual(fresh.namespace, 'fresh-absent-81')
        self.assertEqual(ordinary.namespace, 'ordinary-absent-81')
        with self.assertRaises(CustodyError):
            verify_adverse_fresh(None, {}, {}, pins=pins,
                source=dict(gate_attempted=True, provider_used=False,
                            registry_bound=False, retained_originals=()))
        with self.assertRaises(CustodyError):
            verify_adverse_ordinary(None, empty, pins=pins,
                source=dict(factory_attempted=True, factory_returned=False,
                            registry_bound=False, retained_originals=()))

    def test_coherent_partial_ordinary_prefix_is_admitted_only_as_81(self):
        fixture, system, pins = self.make_system()
        # One complete ordinary role probe is a coherent prefix; its returned
        # identity is not elevated to the full sample acceptance.
        role = fixture.pinned['roles']['owner']
        system.role_probe('owner', role['pid'], fixture.deadline)
        evidence = system.evidence()
        transcript = system.retained_transcript()
        source = dict(factory_attempted=True, factory_returned=True,
                      registry_bound=True, retained_originals=tuple(
                          row.pid for row in system._io.retained_originals.values()))

        verified = verify_adverse_ordinary(evidence, transcript, pins=pins, source=source)
        self.assertEqual(verified.namespace, 'ordinary-prefix-81')
        self.assertEqual(verified.serial_count, 3)
        with self.assertRaises(CustodyError):
            verify_adverse_fresh(evidence, transcript['raw_streams'],
                {row['role']: row['input_data'] for row in transcript['requests']
                 if row['input_data'] is not None}, pins=pins,
                source=dict(gate_attempted=True, provider_used=True,
                            registry_bound=True, retained_originals=source['retained_originals']))

        wrong_roster = dict(source, retained_originals=tuple(reversed(source['retained_originals'])))
        with self.assertRaises(CustodyError):
            verify_adverse_ordinary(evidence, transcript, pins=pins, source=wrong_roster)

    def test_boot_probe_cannot_enter_ordinary_registry_namespace(self):
        fixture, system, pins = self.make_system()
        system.boot_probe(fixture.deadline)
        with self.assertRaises(CustodyError):
            verify_ordinary(system.evidence(), system.retained_transcript(), pins=pins)

    def test_uncertain_final_ordinary_request_remains_adverse_prefix(self):
        fixture, system, pins = self.make_system()
        fixture.partial_write = True
        role = fixture.pinned['roles']['owner']
        with self.assertRaises(Refusal):
            system.role_probe('owner', role['pid'], fixture.deadline)
        evidence = system.evidence()
        transcript = system.retained_transcript()
        source = dict(factory_attempted=True, factory_returned=True,
                      registry_bound=True, retained_originals=tuple(
                          row.pid for row in system._io.retained_originals.values()))

        with self.assertRaises(CustodyError):
            verify_adverse_ordinary(evidence, transcript, pins=pins, source=source)
        self.assertTrue(evidence['blocked'])
        self.assertEqual(transcript['operations'][-1]['status'], 'uncertain')


if __name__ == '__main__':
    unittest.main()
