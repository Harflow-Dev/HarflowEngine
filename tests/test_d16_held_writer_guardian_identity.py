"""Fake-only tests for the original guardian identity gate."""

from dataclasses import replace
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from d16_runtime.held_writer_guardian_identity import (
    GuardianIdentityProbe,
    GuardianKernelRow,
    GuardianObservation,
)
from d16_runtime.held_writer_host_connect import Interruption
from d16_runtime.policy import CustodyError


BOOT = "12345678-1234-1234-1234-123456789abc"
INNER = dict(pid=80, ppid=5, uid=503, start_seconds=10,
             start_microseconds=2, boot=BOOT,
             executable="/usr/bin/python3")
GUARDIAN_PATH = "/private/tmp/d16/guardian"


class Original:
    def __init__(self):
        self.pid = 81
        self.stdin, self.stdout, self.stderr = object(), object(), object()


class Keeper:
    def __init__(self, child, snapshot):
        self.child = child
        self.stdin, self.stdout, self.stderr = child.stdin, child.stdout, child.stderr
        self.snapshot = snapshot
        self.close_started = False


def row(pid=81, parent=80, uid=503, euid=503, boot=BOOT,
        start_seconds=11, start_microseconds=3,
        executable=GUARDIAN_PATH, state=1):
    return GuardianKernelRow(pid, parent, uid, euid, boot, start_seconds,
                             start_microseconds, executable, state)


class GuardianIdentityProbeTests(unittest.TestCase):
    def setUp(self):
        from test_d16_held_writer_host_connect import HostConnectTests
        self.snapshot = HostConnectTests.opened_snapshot()
        self.child = Original()
        self.keeper = Keeper(self.child, self.snapshot)
        self.inner = dict(INNER)
        self.guard = Interruption()
        self.now_values = iter((200, 201))
        self.now = lambda: next(self.now_values)
        self.calls = []
        self.observation = GuardianObservation(
            row(), row(), row(pid=80, parent=5, start_seconds=10,
                              start_microseconds=2,
                              executable=INNER["executable"]))
        self.probe = GuardianIdentityProbe(
            query=self.query, expected_executable=GUARDIAN_PATH)

    def query(self, child, inner, boot, deadline):
        self.calls.append((child, inner, boot, deadline))
        return self.observation

    def observe(self, probe=None):
        return (probe or self.probe).observe(
            child=self.child, keeper=self.keeper, snapshot=self.snapshot,
            inner=self.inner, boot=BOOT, deadline=300,
            now_ns=self.now, guard=self.guard,
            is_open=lambda value: value.clean_ready is True and not value.done
                and value.close_started_ns is None and value.close_reason is None
                and value.wait_status is None and not value.stdout_eof
                and not value.stderr_eof and not value.faults
                and value.final_frame is None)

    def test_binds_original_guardian_child_and_inner_role_with_bookended_observation(self):
        result = self.observe()

        self.assertIs(result, self.observation)
        self.assertEqual(len(self.calls), 1)
        self.assertIs(self.calls[0][0], self.child)
        self.assertEqual(self.calls[0][1], self.inner)
        self.assertEqual(self.calls[0][2:], (BOOT, 300))
        self.assertEqual((self.probe.before_ns, self.probe.after_ns), (200, 201))
        self.assertIsNone(self.probe.error)

    def test_rejects_wrong_guardian_or_inner_metadata(self):
        invalid = (
            replace(row(), pid=82),
            replace(row(), parent=79),
            replace(row(), uid=502, euid=502),
            replace(row(), euid=502),
            replace(row(), boot="aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa"),
            replace(row(), executable="/different/guardian"),
            replace(row(), state=5),
            replace(row(), state=True),
        )
        for bad in invalid:
            with self.subTest(bad=bad):
                self.calls.clear()
                self.now_values = iter((200, 201))
                self.observation = GuardianObservation(
                    bad, bad, self.observation.inner)
                self.probe = GuardianIdentityProbe(
                    query=self.query, expected_executable=GUARDIAN_PATH)
                with self.assertRaises(CustodyError):
                    self.observe()
                self.assertEqual(len(self.calls), 1)
                self.assertIsNotNone(self.probe.observation)

        self.observation = GuardianObservation(
            row(), replace(row(), start_seconds=12), self.observation.inner)
        self.calls.clear()
        self.now_values = iter((200, 201))
        self.probe = GuardianIdentityProbe(
            query=self.query, expected_executable=GUARDIAN_PATH)
        with self.assertRaises(CustodyError):
            self.observe()

        self.observation = GuardianObservation(
            row(), row(), replace(self.observation.inner, start_microseconds=4))
        self.calls.clear()
        self.now_values = iter((200, 201))
        self.probe = GuardianIdentityProbe(
            query=self.query, expected_executable=GUARDIAN_PATH)
        with self.assertRaises(CustodyError):
            self.observe()

    def test_refuses_when_close_starts_during_query_even_with_stale_open_snapshot(self):
        def query(child, inner, boot, deadline):
            self.keeper.close_started = True
            return self.observation

        probe = GuardianIdentityProbe(query=query,
                                      expected_executable=GUARDIAN_PATH)
        with self.assertRaises(CustodyError):
            self.observe(probe)
        self.assertIs(probe.observation, self.observation)
        self.assertEqual((probe.before_ns, probe.after_ns), (200, 201))
        self.assertIsNotNone(probe.error)

    def test_retains_observation_when_child_and_keeper_pipe_set_are_jointly_replaced(self):
        def query(child, inner, boot, deadline):
            child.stdin, child.stdout, child.stderr = object(), object(), object()
            self.keeper.stdin, self.keeper.stdout, self.keeper.stderr = (
                child.stdin, child.stdout, child.stderr)
            return self.observation

        probe = GuardianIdentityProbe(query=query,
                                      expected_executable=GUARDIAN_PATH)
        with self.assertRaises(CustodyError):
            self.observe(probe)
        self.assertIs(probe.observation, self.observation)

    def test_refuses_missing_or_aliased_original_pipes_before_query(self):
        self.keeper.stdout = self.child.stdin
        probe = GuardianIdentityProbe(query=self.query,
                                      expected_executable=GUARDIAN_PATH)
        with self.assertRaises(CustodyError):
            self.observe(probe)
        self.assertEqual(self.calls, [])
        self.assertIsNone(probe.observation)

    def test_refuses_expiry_and_preserves_first_query_interruption(self):
        self.now_values = iter((300,))
        with self.assertRaises(CustodyError):
            self.observe()
        self.assertEqual(self.calls, [])
        self.assertTrue(self.probe.used)

        self.calls.clear()
        self.now_values = iter((299, 300))
        probe = GuardianIdentityProbe(query=self.query,
                                      expected_executable=GUARDIAN_PATH)
        with self.assertRaises(CustodyError):
            self.observe(probe)
        self.assertEqual(len(self.calls), 1)
        self.assertIs(probe.observation, self.observation)

        interruption = KeyboardInterrupt("first query interruption")
        self.now_values = iter((200, 201))
        def interrupted(*_args):
            raise interruption
        probe = GuardianIdentityProbe(query=interrupted,
                                      expected_executable=GUARDIAN_PATH)
        with self.assertRaises(KeyboardInterrupt) as caught:
            self.observe(probe)
        self.assertIs(caught.exception, interruption)
        self.assertIs(self.guard.original, interruption)
        self.assertIs(probe.error, interruption)

    def test_one_shot_probe_never_repeats_the_query(self):
        self.observe()
        with self.assertRaises(CustodyError):
            self.observe()
        self.assertEqual(len(self.calls), 1)

    def test_host_connector_runs_identity_query_after_admission_before_ready_token(self):
        from test_d16_held_writer_host_connect import HostConnectTests
        from d16_runtime import held_writer_host_connect as host_module

        helper = HostConnectTests()
        host_holder = {}
        order = []
        child = Original()
        snapshot = HostConnectTests.opened_snapshot()
        keeper = Keeper(child, snapshot)
        inner_row = row(pid=80, parent=5, start_seconds=10,
                        start_microseconds=2, executable=INNER["executable"])

        def query(original, inner, boot, deadline):
            order.append("guardian")
            host = host_holder["host"]
            self.assertIs(original, child)
            self.assertIsNone(host.token)
            self.assertEqual(inner["pid"], 80)
            return GuardianObservation(
                row(parent=80), row(parent=80), inner_row)

        probe = GuardianIdentityProbe(query=query,
                                      expected_executable=GUARDIAN_PATH)
        host = helper.make_host(guardian_identity=probe)
        host_holder["host"] = host
        host.original = child
        host.keeper = keeper
        host.supervisor_identity.update(INNER)

        def sampler_factory(read_named, snapshot_port, guard, now_ns, deadline, _retain):
            sampling = helper.sampler(host, read_named=read_named,
                keeper_snapshot=snapshot_port, recorder=host.recorder)
            sampler = sampling.sampler
            def admit():
                order.append("admit")
                read_named("held-ready.json", 16384)
            object.__setattr__(sampler, "admit", admit)
            self.assertIs(sampler.now_ns, host.now_ns)
            self.assertIs(sampler.read_named, read_named)
            self.assertIs(sampler.keeper_snapshot, snapshot_port)
            self.assertIs(sampler.recorder, host.recorder)
            return host_module.Sampling(sampler, object())

        host.sampler_factory = sampler_factory

        class CaseReader:
            def __init__(self, _fd, **_kwargs): pass
            def __call__(self, _name, _cap): return {"data": b"ready-artifact"}

        with patch.object(host_module, "CaseReader", CaseReader):
            result = host.ready(snapshot, deadline=1000)

        self.assertEqual(order, ["admit", "guardian"])
        self.assertIs(result.admission, host.token)
        self.assertEqual(host.ready_bytes, b"ready-artifact")
        self.assertIsNotNone(probe.observation)


if __name__ == "__main__":
    unittest.main()
