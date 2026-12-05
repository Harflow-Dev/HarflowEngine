"""Fake-only tests for the composed phase entry guards."""

import unittest
from unittest.mock import patch

import d16_runtime.held_writer_composed_entry as composed
from d16_runtime import held_writer_guardian_phase as guardian_phase
from d16_runtime import held_writer_inner_phase as inner_phase
from d16_runtime import held_writer_wrapper_phase as wrapper_phase
from d16_runtime.held_writer_inner_child import Launch
from d16_runtime.held_writer_native_lane import ParentBinding
from d16_runtime.held_writer_owner_handoff import Classification, InnerSpec
from d16_runtime.policy import CustodyError
import test_d16_held_writer_inner_child as child_tests
from test_d16_held_writer_lane_owner_bridge import BridgeFixture
from test_d16_held_writer_lane_probe import CaptureHarness
from test_d16_held_writer_owner_handoff import Harness


class ComposedEntryTests(unittest.TestCase):
    def phase(self, role, harness, *, admit=None, guardian_arguments=(), lane=None,
              envelope=None):
        return composed.Phase(
            role=role,
            source=object(),
            context=harness.context,
            ports=harness.ports,
            admit=admit or (lambda source, _role, _context, _envelope: source),
            envelope=harness.envelope if envelope is None else envelope,
            lane=lane,
            guardian_arguments=guardian_arguments,
        )

    def test_inner_phase_replaces_cache_candidate_and_preserves_without_claim(self):
        harness = Harness(cache_class=Classification.REFUSED,
                         cache_status=1 << 8, cache_effect=object())
        phase = self.phase("inner", harness)

        with self.assertRaises(CustodyError):
            inner_phase.guardian(phase)
        self.assertFalse(phase.used)

        result = composed.inner_entry(phase)

        self.assertEqual((result.kind, result.code), ("preserved", None))
        names = [name for name, _args in harness.events]
        self.assertEqual(names, ["inner_gate", "cache_check"])
        self.assertNotIn("cache_candidate", names)
        self.assertNotIn("claim", names)
        self.assertNotIn("initialize", names)
        self.assertNotIn("verify_proof", names)
        self.assertNotIn("publish_proof", names)
        self.assertIsNone(phase.handoff.proof)
        with self.assertRaises(CustodyError):
            composed.inner_entry(phase)

    def test_phase_rejects_wrong_role_and_replacement_source_before_handoff(self):
        harness = Harness()
        replacement = object()
        phase = self.phase("inner", harness,
                           admit=lambda *_args: replacement)

        with self.assertRaises(CustodyError):
            composed.wrapper_entry(phase)
        self.assertFalse(phase.used)

        with self.assertRaises(CustodyError):
            composed.inner_entry(phase)
        self.assertTrue(phase.used)
        self.assertEqual(harness.events, [])

    def test_nonwrapper_phase_rejects_lane_before_any_callback(self):
        for role in ("inner", "guardian"):
            with self.subTest(role=role):
                harness = Harness()
                with self.assertRaises(CustodyError):
                    self.phase(role, harness, lane=object())
                self.assertEqual(harness.events, [])

    def test_wrapper_authenticates_exact_spec_before_one_shot_bridge_construction(self):
        harness = Harness()
        lane_fixture = BridgeFixture()
        try:
            child_fixture = child_tests.Fixture(context_binding=harness.context.binding)
            child = child_fixture.make_child()
            probe_harness = CaptureHarness()
            probe = probe_harness.probe()
            probe_arguments = (
                ("capture_factory", probe._factory),
                ("open_stdin", probe._open),
                ("close_stdin", probe._close),
                ("audit", probe._audit),
                ("now_ns", probe._now),
                ("budget_ns", probe._budget),
            )
            outer = child_fixture.outer
            lane_binding = composed.LaneBinding(
                outer=outer,
                registered_boot=child_tests.BOOT,
                label=child_tests.LABEL,
                packet=child_tests.PACKET,
                nonce=child_tests.NONCE,
                attempt="fedcba9876543210fedcba9876543210",
                launch=Launch("/scratch", (("LC_ALL", "C"),)),
                expected_executable=child_tests.EXECUTABLE,
                deadline_ns=10_000_000_000,
                clock_domain="monotonic",
                workspace=ParentBinding(
                    lane_fixture.fs.workspace,
                    lane_fixture.fs.workspace_stat.identity,
                    lambda: True,
                ),
                private=ParentBinding(
                    lane_fixture.fs.private,
                    lane_fixture.fs.private_stat.identity,
                    lambda: True,
                ),
            )
            lane_ports = composed.LanePorts(
                child=child.ports,
                filesystem=lane_fixture.fs,
                timestamp=lambda: "2026-12-04T12:00:00Z",
                probe=probe_arguments,
                artifact_io_provider=lambda *_args: None,
                authenticate_artifacts=lambda *_args: None,
                now_ns=lambda: 1,
                sleep=lambda _seconds: None,
            )
            lane = composed.AfterAuthenticationLane(lane_binding, lane_ports)
            phase = self.phase("wrapper", harness, lane=lane)
            marker = RuntimeError("stop after actual bridge construction")

            with self.assertRaises(CustodyError):
                wrapper_phase.guardian(phase)
            self.assertFalse(phase.used)

            with patch.object(wrapper_phase.CommittedLaneBridge, "__call__",
                              side_effect=marker):
                with self.assertRaisesRegex(RuntimeError,
                                            "stop after actual bridge construction"):
                    composed.wrapper_entry(phase)

            spec = lane.issued
            self.assertIs(type(spec), InnerSpec)
            self.assertIs(lane.issued, spec)
            self.assertIs(lane.spec, spec)
            self.assertIs(spec.context, harness.context)
            self.assertIs(spec.authentication, harness.auth)
            self.assertIs(lane.child.spec, spec)
            self.assertIs(lane.child.guard, phase.handoff)
            self.assertIs(lane.bridge.spec, spec)
            self.assertIs(lane.bridge.guard, phase.handoff)
            self.assertFalse(lane.child._started)
            self.assertFalse(lane.native.attempted)
            self.assertEqual(
                [name for name, _args in harness.events],
                ["wrapper_gate", "instructions", "authenticate", "inner_spec"],
            )
            replacement = InnerSpec(spec.context, spec.authentication, spec.envelope)
            with self.assertRaises(CustodyError):
                lane(replacement)
            with self.assertRaises(CustodyError):
                lane(spec)
        finally:
            lane_fixture.close()

    def test_guardian_uses_bound_entry_after_admission_and_gate(self):
        harness = Harness()
        source = object()
        observed = []

        def admit(candidate, role, context, envelope):
            observed.append(("admit", candidate, role, context, envelope))
            return candidate

        arguments = (
            ("spec_path", "/scratch/guardian-spec.json"),
            ("expected_parent", object()),
            ("expected_boot", "boot-1234"),
            ("prespawn_ns", 100),
            ("expected_groups", ()),
            ("effects", object()),
        )
        phase = self.phase("guardian", harness, admit=admit,
                           guardian_arguments=arguments)

        with self.assertRaises(CustodyError):
            guardian_phase.outer(phase)
        self.assertFalse(phase.used)

        def bound_entry(**kwargs):
            observed.append(("run_bound", kwargs))
            return "guardian-result"

        phase.source = source
        with patch.object(guardian_phase, "run_bound", bound_entry):
            result = composed.guardian_entry(phase)

        self.assertEqual(result, "guardian-result")
        self.assertEqual([item[0] for item in observed], ["admit", "run_bound"])
        self.assertIs(observed[0][1], source)
        self.assertEqual(observed[0][2], "guardian")
        self.assertEqual([name for name, _args in harness.events], ["guardian_gate"])
        self.assertEqual(observed[1][1], dict(arguments))
        with self.assertRaises(CustodyError):
            composed.guardian_entry(phase)

    def test_guardian_rejects_foreign_or_malformed_envelope_before_gate(self):
        for envelope in (object(),):
            with self.subTest(envelope=envelope):
                harness = Harness()
                phase = self.phase("guardian", harness, envelope=envelope,
                                   guardian_arguments=self.guardian_arguments())
                with patch.object(guardian_phase, "run_bound") as run_bound:
                    with self.assertRaises(CustodyError):
                        composed.guardian_entry(phase)
                run_bound.assert_not_called()
                self.assertNotIn("guardian_gate", [name for name, _ in harness.events])

        harness = Harness()
        foreign = type(harness.envelope)(type(harness.context)(object()), b"foreign")
        phase = self.phase("guardian", harness, envelope=foreign,
                           guardian_arguments=self.guardian_arguments())
        with patch.object(guardian_phase, "run_bound") as run_bound:
            with self.assertRaises(CustodyError):
                composed.guardian_entry(phase)
        run_bound.assert_not_called()
        self.assertNotIn("guardian_gate", [name for name, _ in harness.events])

    def test_guardian_rejects_duplicate_or_extra_arguments_before_callbacks(self):
        for arguments in (
            self.guardian_arguments() + (("effects", object()),),
            self.guardian_arguments() + (("extra", object()),),
        ):
            with self.subTest(arguments=arguments):
                harness = Harness()
                with self.assertRaises(CustodyError):
                    self.phase("guardian", harness, guardian_arguments=arguments)
                self.assertEqual(harness.events, [])

    @staticmethod
    def guardian_arguments():
        return (
            ("spec_path", "/scratch/guardian-spec.json"),
            ("expected_parent", object()),
            ("expected_boot", "boot-1234"),
            ("prespawn_ns", 100),
            ("expected_groups", ()),
            ("effects", object()),
        )


if __name__ == "__main__":
    unittest.main()
