"""Mock-only checks for the original guardian transport projection."""

from dataclasses import replace
from types import SimpleNamespace
import hashlib
import unittest

from d16_runtime.held_guardian_keeper import Snapshot
from d16_runtime.held_guardian_keeper_thread import Adapter
from d16_runtime.held_writer_guardian_identity import (
    GuardianIdentityProbe, GuardianKernelRow, GuardianObservation,
)
from d16_runtime.held_writer_guardian_transport_projection import GuardianTransportProjection
from d16_runtime.held_writer_host_connect import Admission, HostConnect
from d16_runtime.held_writer_supervisor import FinalReceipt, Outcome, Supervisor
from d16_runtime.policy import CustodyError
from test_d16_held_writer_guardian_transport_codec import (
    BOOT, CASE_NONCE, fixture as codec_fixture,
)


GUARDIAN = '/private/tmp/d16/guardian'
INNER = dict(pid=80, parent=5, uid=503, boot=BOOT, start_seconds=10,
             start_microseconds=2, executable='/usr/bin/python3')


def _kernel(identity, state):
    return GuardianKernelRow(identity['pid'], identity['parent'], identity['uid'],
        identity['uid'], identity['boot'], identity['start_seconds'],
        identity['start_microseconds'], identity['executable'], state)


def settled_fixture(raw_status=0, *, unknown_clock=False):
    """Assemble exact typed owners and captured bytes without calling any effects."""
    _document, expected, _stdout, _ready_line, _final_line = codec_fixture()
    guardian = dict(expected['guardian'])
    guardian.update(pid=81, parent=INNER['pid'], executable=GUARDIAN)
    expected.update(guardian=guardian, inner=dict(INNER), boot=BOOT)
    expected['attempt'] = 'b' * 32
    expected['case_nonce'] = CASE_NONCE
    doc_status = raw_status
    qualification = raw_status == 0
    ready_bytes = b'{"case_nonce":"' + CASE_NONCE.encode() + b'"}'
    final_bytes = (b'{"case_nonce":"' + CASE_NONCE.encode()
                   + b'","qualification_candidate":' + str(qualification).lower().encode() + b'}')
    ready_line = (b'D16-HELD-READY ' + CASE_NONCE.encode() + b' 100 '
                  + hashlib.sha256(ready_bytes).hexdigest().encode() + b'\n')
    final_line = (b'D16-HELD-FINAL ' + CASE_NONCE.encode() + b' '
                  + hashlib.sha256(final_bytes).hexdigest().encode() + b'\n')
    stdout = ready_line + final_line

    identity_probe = GuardianIdentityProbe(query=lambda *args: None,
                                           expected_executable=GUARDIAN)
    identity_probe.used = True
    # Both rows prove the same process identity; the live scheduler state may
    # legitimately change while the process remains the same process.
    identity_probe.observation = GuardianObservation(
        _kernel(guardian, 2), _kernel(guardian, 3), _kernel(INNER, 1))

    host = HostConnect(base='/scratch/d16', nonce=CASE_NONCE, boot=BOOT,
        observer_sha256='b' * 64,
        supervisor_identity=dict(pid=INNER['pid'], ppid=INNER['parent'], uid=INNER['uid'],
            start_seconds=INNER['start_seconds'], start_microseconds=INNER['start_microseconds'],
            boot=BOOT, executable=INNER['executable']),
        spawn_factory=lambda *args: None, keeper_options={'waitpid': lambda *args: None},
        ready_directory_fd=9, recorder_directory_fd=10,
        ready_directory=dict(device=1, inode=11), recorder_directory=dict(device=1, inode=12),
        filesystem=SimpleNamespace(), sampler_factory=lambda *args: None,
        admission=Admission(registry=object(), probe=lambda *args: {}),
        collector_factory=lambda *args: None, now_ns=lambda: 100,
        park=lambda *args: None, recorder=lambda *args: None,
        guardian_identity=identity_probe)
    ports = host.ports()
    supervisor = Supervisor(ports, spec_path='/scratch/spec', expected_parent={'pid': 5},
        expected_boot=BOOT, expected_groups={'gid': 503, 'egid': 503, 'supplementary': ()},
        nonce=CASE_NONCE)
    projection = GuardianTransportProjection(host, supervisor,
        expected=expected, attempt=expected['attempt'])
    child = SimpleNamespace(pid=guardian['pid'], stdin=object(), stdout=object(), stderr=object())
    keeper = object.__new__(Adapter)
    keeper.child = child
    keeper.stdin, keeper.stdout, keeper.stderr = child.stdin, child.stdout, child.stderr
    host.original, host.keeper = child, keeper
    host.nonce, host.boot = CASE_NONCE, BOOT
    host.spawn_bracket = (90, 95)
    host.guardian_observation = identity_probe.observation
    host.raw_wait = (guardian['pid'], doc_status)
    host._wait_timing.before_ns = None if unknown_clock else 140
    host._wait_timing.after_ns = 141
    if unknown_clock:
        host._wait_timing.faults = ('before_clock_invalid',)
    host.final_bytes, host.ready_bytes, host.retained_bytes = final_bytes, ready_bytes, b'retained'
    host.final_snapshot = Snapshot(stdout, b'', b'', ready_line, final_line,
        100, 120, 'requested', 130, 131, None, None, True, True,
        doc_status >> 8, (), True, True, 130, 132, 125)
    keeper._keeper = SimpleNamespace(snapshot=host.final_snapshot)
    keeper._wait_refusal = None
    host.final_decoded = FinalReceipt(final_bytes, CASE_NONCE, BOOT, True,
                                      qualification, True)
    host.final_reader = SimpleNamespace(receipts=[
        dict(name='held-final.json', data=final_bytes, refusal=None),
        dict(name='held-retained.json', data=host.retained_bytes, refusal=None)])
    # This is the exact returned Outcome and owner graph at the projection boundary.
    outcome = Outcome('confirmed' if qualification else 'adverse_settled', (), child,
        (child.stdin, child.stdout, child.stderr), keeper, True, 10**12)
    supervisor.used = True
    supervisor.original, supervisor.keeper = child, keeper
    supervisor.pipes = outcome.pipes
    supervisor._returned_outcome = outcome
    return projection, host, supervisor, outcome, expected


class GuardianTransportProjectionTests(unittest.TestCase):
    def projection(self, raw_status=0, **kwargs):
        projection, host, supervisor, outcome, expected = settled_fixture(raw_status, **kwargs)
        return projection, host, supervisor, outcome, expected

    def test_projects_matching_raw_success_and_adverse_status_once(self):
        for status in (0, 76 << 8):
            with self.subTest(status=status):
                projection, _host, _supervisor, outcome, expected = self.projection(status)
                raw = projection.project(outcome)
                from d16_runtime.held_writer_guardian_transport_codec import decode
                decoded = decode(raw, expected=expected)
                self.assertEqual(decoded['wait']['raw_status'], status)
                self.assertEqual(decoded['eligible'], True)
                with self.assertRaises(CustodyError):
                    projection.project(outcome)

    def test_accepts_same_process_identity_across_live_scheduler_state_transition(self):
        projection, _host, _supervisor, outcome, expected = self.projection()
        from d16_runtime.held_writer_guardian_transport_codec import decode
        decoded = decode(projection.project(outcome), expected=expected)
        self.assertEqual(decoded['guardian'], expected['guardian'])

    def test_rejects_lookalike_outcome_snapshot_wait_metadata_and_artifact(self):
        mutations = (
            ('lookalike outcome', lambda h, s, o: o, lambda o: replace(o)),
            ('lookalike snapshot', lambda h, s, o: setattr(h, 'final_snapshot', replace(h.final_snapshot)), None),
            ('wrong wait pid', lambda h, s, o: setattr(h, 'raw_wait', (h.raw_wait[0] + 1, h.raw_wait[1])), None),
            ('metadata drift', lambda h, s, o: setattr(h.guardian_identity, 'observation', replace(
                h.guardian_identity.observation, after=replace(h.guardian_identity.observation.after, pid=82))),
                None),
            ('artifact drift', lambda h, s, o: setattr(h, 'final_bytes', h.final_bytes + b'changed'), None),
        )
        for label, mutate, candidate in mutations:
            with self.subTest(mutation=label):
                projection, host, supervisor, outcome, _expected = self.projection()
                mutate(host, supervisor, outcome)
                with self.assertRaises(CustodyError):
                    projection.project(outcome if candidate is None else candidate(outcome))
                self.assertIsNotNone(projection.observations)

    def test_unknown_wait_clock_stays_adverse_and_projection_has_no_effect_ports(self):
        projection, host, _supervisor, outcome, expected = self.projection(unknown_clock=True)
        forbidden = ('spawn', 'keeper_factory', 'ready', 'sample', 'fresh_gate',
                     'collector_start', 'collector_finish', 'collector_finalize',
                     'sampler_settled', 'final_receipt', 'observe_keeper', 'journal')
        calls = []
        for name in forbidden:
            callback = getattr(host, name, None)
            if callback is not None:
                setattr(host, name, lambda *args, _name=name, **kwargs: calls.append(_name))
        from d16_runtime.held_writer_guardian_transport_codec import decode
        decoded = decode(projection.project(outcome), expected=expected)
        self.assertFalse(decoded['eligible'])
        self.assertIsNone(decoded['wait']['before_ns'])
        self.assertIn('before_clock_invalid', decoded['faults'])
        self.assertEqual(calls, [])
        self.assertIs(projection.observations['snapshot'], host.final_snapshot)


if __name__ == '__main__':
    unittest.main()
