"""Mock-only tests for late guardian enrollment from original metadata."""

from dataclasses import FrozenInstanceError, replace
import hashlib
import unittest

from d16_runtime.held_writer_guardian_identity import GuardianObservation
from d16_runtime.held_writer_guardian_late_projection import (
    LateGuardianTransportProjection,
)
from d16_runtime.held_writer_guardian_transport_codec import decode
from d16_runtime.policy import CustodyError
from test_d16_held_writer_guardian_transport_projection import settled_fixture


PINNED_GUARDIAN_EXECUTABLE = '/private/tmp/d16/guardian'


def late_fixture(raw_status=0, *, unknown_clock=False,
                 guardian_executable=PINNED_GUARDIAN_EXECUTABLE):
    _original, host, supervisor, outcome, expected = settled_fixture(
        raw_status, unknown_clock=unknown_clock)
    expected.pop('guardian')

    # The shared settled fixture models the original run after it returned.
    # Rewind only the fake owner fields needed to construct the pre-run adapter,
    # then restore the exact returned owner graph before calling project().
    original = host.original
    keeper = host.keeper
    pipes = supervisor.pipes
    returned_outcome = supervisor._returned_outcome
    host.original = host.keeper = None
    supervisor.used = False
    supervisor.original = supervisor.keeper = None
    supervisor.pipes = None
    supervisor._returned_outcome = None
    projection = LateGuardianTransportProjection(
        host, supervisor, expected=expected, attempt=expected['attempt'],
        guardian_executable=guardian_executable)
    host.original, host.keeper = original, keeper
    supervisor.used = True
    supervisor.original, supervisor.keeper = original, keeper
    supervisor.pipes, supervisor._returned_outcome = pipes, returned_outcome
    return projection, host, outcome, expected


class LateGuardianTransportProjectionTests(unittest.TestCase):
    def test_enrolls_independently_bound_executable_and_late_identity_once(self):
        projection, _host, outcome, expected = late_fixture()
        raw = projection.project(outcome)
        context = dict(expected, guardian={
            key: getattr(projection.enrollment.guardian, key)
            for key in ('pid', 'parent', 'uid', 'boot', 'start_seconds',
                        'start_microseconds', 'executable')})
        document = decode(raw, expected=context)
        self.assertEqual(document['guardian']['executable'],
                         projection.enrollment.guardian_executable)
        self.assertEqual(document['guardian']['pid'], outcome.original.pid)
        self.assertEqual(projection.enrollment.transport_sha256,
                         hashlib.sha256(raw).hexdigest())
        with self.assertRaises(FrozenInstanceError):
            projection.enrollment.guardian.pid = 999
        with self.assertRaises(CustodyError):
            projection.project(outcome)

    def test_refuses_caller_supplied_guardian_context(self):
        _original, host, supervisor, _outcome, expected = settled_fixture()
        with self.assertRaises(CustodyError):
            LateGuardianTransportProjection(host, supervisor, expected=expected,
                attempt=expected['attempt'], guardian_executable='/private/tmp/d16/guardian')

    def test_executable_pin_is_independent_and_refuses_constructor_mismatch(self):
        projection, host, _outcome, _expected = late_fixture()
        self.assertEqual(projection.guardian_executable,
                         PINNED_GUARDIAN_EXECUTABLE)
        self.assertEqual(host.guardian_identity.expected_executable,
                         PINNED_GUARDIAN_EXECUTABLE)
        with self.assertRaises(CustodyError):
            late_fixture(guardian_executable='/private/tmp/d16/unpinned')

    def test_post_freeze_probe_executable_drift_refuses_and_retains_observations(self):
        projection, host, outcome, _expected = late_fixture()
        observation = host.guardian_identity.observation
        host.guardian_identity.expected_executable = '/private/tmp/d16/replacement'
        with self.assertRaises(CustodyError):
            projection.project(outcome)
        self.assertIs(projection.observations['snapshot'], host.final_snapshot)
        self.assertEqual(projection.observations['transport']['raw_wait'], host.raw_wait)
        self.assertIs(projection.observations['metadata'], observation)
        self.assertIsNone(projection.enrollment)

    def test_refuses_context_drift_stale_metadata_and_owner_alias(self):
        cases = ('context', 'stale metadata', 'owner alias')
        for case in cases:
            with self.subTest(case=case):
                projection, host, outcome, _expected = late_fixture()
                if case == 'context':
                    projection.expected['attempt'] = 'f' * 32
                elif case == 'stale metadata':
                    row = replace(host.guardian_identity.observation.before,
                                  start_microseconds=999998)
                    host.guardian_identity.observation = GuardianObservation(
                        row, host.guardian_identity.observation.after,
                        host.guardian_identity.observation.inner)
                    host.guardian_observation = host.guardian_identity.observation
                else:
                    host.supervisor_identity['pid'] += 1
                with self.assertRaises(CustodyError):
                    projection.project(outcome)
                self.assertIsNotNone(projection.error)

    def test_refuses_wrong_guardian_pid_or_parent(self):
        for field in ('pid', 'parent'):
            with self.subTest(field=field):
                projection, host, outcome, _expected = late_fixture()
                observation = host.guardian_identity.observation
                before = replace(observation.before,
                    **{field: getattr(observation.before, field) + 1})
                after = replace(observation.after,
                    **{field: getattr(observation.after, field) + 1})
                host.guardian_identity.observation = GuardianObservation(
                    before, after, observation.inner)
                host.guardian_observation = host.guardian_identity.observation
                with self.assertRaises(CustodyError):
                    projection.project(outcome)
                self.assertIsNotNone(projection.observations)

    def test_refuses_missing_or_failed_original_metadata(self):
        for failure in ('missing', 'error'):
            with self.subTest(failure=failure):
                projection, host, outcome, _expected = late_fixture()
                if failure == 'missing':
                    host.guardian_identity.observation = None
                    host.guardian_observation = None
                else:
                    host.guardian_identity.error = CustodyError('synthetic query failure')
                with self.assertRaises(CustodyError):
                    projection.project(outcome)
                self.assertIsNotNone(projection.observations)
                self.assertIsNone(projection.enrollment)

    def test_refuses_substituted_outcome_and_keeper(self):
        projection, _host, outcome, _expected = late_fixture()
        with self.assertRaises(CustodyError):
            projection.project(replace(outcome))
        self.assertIsNotNone(projection.observations)

        projection, _host, outcome, _expected = late_fixture()
        with self.assertRaises(CustodyError):
            projection.project(replace(outcome, keeper=object()))
        self.assertIsNotNone(projection.observations)

    def test_refuses_wrong_wait_and_eof_custody(self):
        for field in ('wait', 'eof'):
            with self.subTest(field=field):
                projection, host, outcome, _expected = late_fixture()
                if field == 'wait':
                    host.raw_wait = (host.raw_wait[0] + 1, host.raw_wait[1])
                else:
                    host.final_snapshot = replace(host.final_snapshot, stdout_eof=False)
                with self.assertRaises(CustodyError):
                    projection.project(outcome)
                self.assertIsNotNone(projection.observations)

    def test_adverse_outcome_retains_identity_only_without_effect_ports(self):
        projection, host, outcome, expected = late_fixture(76 << 8, unknown_clock=True)
        calls = []
        for name in ('spawn', 'keeper_factory', 'ready', 'sample', 'fresh_gate',
                     'collector_start', 'collector_finish', 'collector_finalize',
                     'sampler_settled', 'final_receipt', 'observe_keeper', 'journal'):
            callback = getattr(host, name, None)
            if callback is not None:
                setattr(host, name, lambda *args, _name=name, **kwargs: calls.append(_name))
        host.guardian_identity.query = lambda *args: calls.append('probe.query')
        host.guardian_identity.observe = lambda *args, **kwargs: calls.append('probe.observe')
        host.now_ns = lambda: calls.append('clock')
        document = decode(projection.project(outcome),
            expected=dict(expected, guardian={
                key: getattr(projection.enrollment.guardian, key)
                for key in ('pid', 'parent', 'uid', 'boot', 'start_seconds',
                            'start_microseconds', 'executable')}))
        self.assertFalse(document['eligible'])
        self.assertEqual(document['wait']['raw_status'], 76 << 8)
        self.assertEqual(calls, [])
        self.assertIsNotNone(projection.enrollment)

    def test_accepts_valid_live_scheduler_state_drift(self):
        projection, host, outcome, expected = late_fixture()
        observation = host.guardian_identity.observation
        host.guardian_identity.observation = GuardianObservation(
            replace(observation.before, state=1),
            replace(observation.after, state=4), observation.inner)
        host.guardian_observation = host.guardian_identity.observation
        raw = projection.project(outcome)
        actual = projection.enrollment.guardian
        self.assertEqual(actual.executable, PINNED_GUARDIAN_EXECUTABLE)
        self.assertEqual(decode(raw, expected=dict(expected, guardian={
            key: getattr(actual, key) for key in ('pid', 'parent', 'uid', 'boot',
                'start_seconds', 'start_microseconds', 'executable')}))['eligible'], True)

    def test_probe_refusal_keeps_original_local_snapshot_wait_and_metadata(self):
        projection, host, outcome, _expected = late_fixture()
        observation = host.guardian_identity.observation
        changed = replace(observation.before, executable='/private/tmp/d16/other')
        host.guardian_identity.observation = GuardianObservation(
            changed, observation.after, observation.inner)
        host.guardian_observation = host.guardian_identity.observation
        with self.assertRaises(CustodyError):
            projection.project(outcome)
        self.assertIs(projection.observations['snapshot'], host.final_snapshot)
        self.assertEqual(projection.observations['transport']['raw_wait'], host.raw_wait)
        self.assertIs(projection.observations['metadata'], host.guardian_identity.observation)
        self.assertIsNone(projection.enrollment)


if __name__ == '__main__':
    unittest.main()
