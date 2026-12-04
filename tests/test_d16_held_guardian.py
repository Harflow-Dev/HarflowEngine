"""Deterministic, port-only tests for the held guardian coordinator."""

import unittest

from d16_runtime.held_guardian import (
    Admission,
    Enrollment,
    FakeClose,
    FinalCustody,
    Guardian,
    Input,
    Observation,
    OwnedCustody,
    PreClose,
    Ready,
)


BOOT = "12345678-1234-4234-8234-123456789abc"
ROLES = ("fake", "writer", "owner")
IDENTITIES = {"fake": "fake:501", "writer": "writer:502", "owner": "owner:503"}


class Clock:
    def __init__(self, now=100.0):
        self.now = now
        self.readings = []

    def __call__(self):
        self.readings.append(self.now)
        return self.now

    def advance(self, seconds=0.01):
        self.now += seconds


class Port:
    """A scriptable fake for call order, result shape, and deadline checks."""

    def __init__(self, clock, *, admission=None, ready=None, input_result=None,
                 pre_close=None, close=None, observations=None, final=None,
                 owned=None, failures=None, advances=None):
        self.clock = clock
        self.admission = admission or Admission(Enrollment(
            BOOT, IDENTITIES["fake"], IDENTITIES["writer"], IDENTITIES["owner"]))
        self.ready_result = ready or Ready()
        self.input_result = input_result or Input("eof")
        self.pre_close_result = pre_close
        self.close_result = close or FakeClose("closed")
        self.observations = observations
        self.final_result = final
        self.owned_result = owned
        self.failures = failures or {}
        self.advances = dict(advances or {})
        self.calls = []

    def _call(self, name, result=None, *args):
        self.calls.append((name, args))
        if name == "observe" and self.observations is None:
            role = args[0]
            result = Observation(role, BOOT, IDENTITIES[role], self.clock.now + 0.001,
                                 self.clock.now + 0.005, "dead", False)
        elif name == "observe":
            role = args[0]
            template = self.observations[role]
            result = Observation(role, template.boot, template.identity,
                                 self.clock.now + 0.001, self.clock.now + 0.005,
                                 template.outcome, template.contrary)
        elif name == "pre_close" and self.pre_close_result is None:
            result = PreClose(self.clock.now + 0.005)
        elif name == "final_census" and self.final_result is None:
            result = FinalCustody(BOOT, True, True, True, self.clock.now + 0.005)
        elif name == "final_census":
            template = self.final_result
            result = FinalCustody(template.boot, template.roles_absent,
                                  template.discovery_absent, template.holders_clear,
                                  self.clock.now + 0.005, template.known_not_acquired)
        elif name == "settle_owned" and self.owned_result is None:
            result = OwnedCustody(True, True, self.clock.now + 0.005)
        elif name == "settle_owned":
            template = self.owned_result
            result = OwnedCustody(template.complete, template.clean, self.clock.now + 0.005)
        self.clock.advance(self.advances.get(name, 0.01))
        failure = (self.failures.get(name) if isinstance(self.failures, dict)
                   else RuntimeError("injected " + name + " failure")
                   if name in self.failures else None)
        if failure is not None:
            raise failure
        return result

    def admit(self, deadline):
        return self._call("admit", self.admission, deadline)

    def ready(self, admission, ready_at, deadline):
        return self._call("ready", self.ready_result, admission, ready_at, deadline)

    def read_input(self, deadline):
        return self._call("read_input", self.input_result, deadline)

    def pre_close(self, enrollment, deadline):
        return self._call("pre_close", self.pre_close_result, enrollment, deadline)

    def close_fake(self):
        return self._call("close_fake", self.close_result)

    def observe(self, role, enrollment, deadline):
        return self._call("observe", None, role, enrollment, deadline)

    def final_census(self, enrollment, deadline):
        return self._call("final_census", self.final_result, enrollment, deadline)

    def settle_owned(self, deadline):
        return self._call("settle_owned", self.owned_result, deadline)


class HeldGuardianTests(unittest.TestCase):
    def setUp(self):
        self.clock = Clock()

    def run_guardian(self, **port_options):
        port = Port(self.clock, **port_options)
        result = Guardian(port, self.clock).run()
        return port, result

    def test_successful_cooperative_shutdown_observes_sealed_role_order(self):
        port, result = self.run_guardian()
        names = [name for name, _ in port.calls]
        self.assertEqual(names, ["admit", "ready", "read_input", "pre_close",
                                 "close_fake", "observe", "observe", "observe",
                                 "final_census", "settle_owned"])
        self.assertEqual([args[0] for name, args in port.calls if name == "observe"], list(ROLES))
        self.assertTrue(result.qualification_candidate)
        self.assertTrue(result.return_allowed)
        self.assertFalse(result.retain_required)

    def test_input_data_invalidates_qualification_but_keeps_custody_settlement(self):
        port, result = self.run_guardian(input_result=Input("data"))
        self.assertFalse(result.qualification_candidate)
        self.assertTrue(result.return_allowed)
        self.assertFalse(result.retain_required)
        self.assertIn("close_fake", [name for name, _ in port.calls])
        self.assertIn("settle_owned", [name for name, _ in port.calls])

    def test_input_timeout_is_not_treated_as_eof(self):
        port, result = self.run_guardian(input_result=Input("timeout"))
        self.assertFalse(result.qualification_candidate)
        self.assertTrue(result.return_allowed)
        self.assertEqual([name for name, _ in port.calls].count("read_input"), 1)

    def test_input_exception_still_attempts_shutdown_and_custody(self):
        port, result = self.run_guardian(failures={"read_input"})
        names = [name for name, _ in port.calls]
        self.assertEqual(names.count("close_fake"), 1)
        self.assertEqual(names.count("final_census"), 1)
        self.assertEqual(names.count("settle_owned"), 1)
        self.assertFalse(result.qualification_candidate)

    def test_admission_failure_skips_ready_and_input_but_attempts_shutdown(self):
        port, result = self.run_guardian(failures={"admit"})
        names = [name for name, _ in port.calls]
        self.assertEqual(names, ["admit", "pre_close", "close_fake", "final_census", "settle_owned"])
        self.assertFalse(result.qualification_candidate)
        self.assertFalse(result.return_allowed)
        self.assertTrue(result.retain_required)

    def test_ready_write_failure_skips_input_and_still_settles_original_custody(self):
        port, result = self.run_guardian(failures={"ready"})
        names = [name for name, _ in port.calls]
        self.assertNotIn("read_input", names)
        self.assertEqual(names[-2:], ["final_census", "settle_owned"])
        self.assertFalse(result.qualification_candidate)
        self.assertTrue(result.return_allowed)

    def test_late_ready_write_is_adverse_and_input_is_skipped(self):
        port, result = self.run_guardian(advances={"ready": 32.0})
        names = [name for name, _ in port.calls]
        self.assertNotIn("read_input", names)
        self.assertEqual(names.count("close_fake"), 1)
        self.assertEqual(names.count("settle_owned"), 1)
        self.assertFalse(result.qualification_candidate)
        self.assertTrue(result.return_allowed)

    def test_close_unresolved_does_not_skip_role_or_owned_custody_collection(self):
        port, result = self.run_guardian(close=FakeClose("unresolved"))
        names = [name for name, _ in port.calls]
        self.assertEqual(names.count("close_fake"), 1)
        self.assertEqual(names.count("settle_owned"), 1)
        self.assertEqual([args[0] for name, args in port.calls if name == "observe"], list(ROLES))
        self.assertFalse(result.qualification_candidate)

    def test_unresolved_close_requires_retention_even_when_later_census_is_clear(self):
        port, result = self.run_guardian(close=FakeClose("unresolved"))
        self.assertFalse(result.return_allowed)
        self.assertTrue(result.retain_required)
        self.assertIn("final_census", [name for name, _ in port.calls])

    def test_failed_order_preserves_failed_verdict_but_complete_custody_can_return(self):
        observations = {
            "fake": Observation("fake", BOOT, IDENTITIES["fake"], 0.0, 0.0, "dead", False),
            "writer": Observation("writer", BOOT, IDENTITIES["writer"], 0.0, 0.0, "dead", True),
            "owner": Observation("owner", BOOT, IDENTITIES["owner"], 0.0, 0.0, "dead", False),
        }
        port, result = self.run_guardian(observations=observations)
        self.assertFalse(result.qualification_candidate)
        self.assertTrue(result.return_allowed)
        self.assertFalse(result.retain_required)
        self.assertIn("final_census", [name for name, _ in port.calls])

    def test_in_order_first_dead_sample_is_not_contrary_evidence(self):
        observations = {
            role: Observation(role, BOOT, IDENTITIES[role], 110.0 + index * 2,
                              111.0 + index * 2, "dead", False)
            for index, role in enumerate(ROLES)
        }
        port, result = self.run_guardian(observations=observations)
        self.assertTrue(result.qualification_candidate)
        self.assertFalse(result.retain_required)

    def test_missing_discovery_absence_or_holder_clearance_requires_retention(self):
        port, result = self.run_guardian(final=FinalCustody(BOOT, True, False, True, 118.0))
        self.assertFalse(result.return_allowed)
        self.assertTrue(result.retain_required)
        self.assertFalse(result.qualification_candidate)

    def test_missing_owned_wait_or_eof_requires_retention(self):
        port, result = self.run_guardian(owned=OwnedCustody(False, False, 119.0))
        self.assertFalse(result.return_allowed)
        self.assertTrue(result.retain_required)

    def test_preclose_exception_still_attempts_close_and_owned_settlement(self):
        port, result = self.run_guardian(failures={"pre_close"})
        names = [name for name, _ in port.calls]
        self.assertEqual(names.count("close_fake"), 1)
        self.assertEqual(names.count("final_census"), 1)
        self.assertEqual(names.count("settle_owned"), 1)
        self.assertFalse(result.qualification_candidate)

    def test_system_exit_from_port_still_closes_and_settles_once(self):
        port, result = self.run_guardian(failures={"pre_close": SystemExit(7)})
        names = [name for name, _ in port.calls]
        self.assertEqual(names.count("close_fake"), 1)
        self.assertEqual(names.count("settle_owned"), 1)
        self.assertFalse(result.qualification_candidate)
        self.assertTrue(result.return_allowed)
        self.assertFalse(result.retain_required)

    def test_system_exit_from_clock_forces_cooperative_close_and_settle_none(self):
        class ExitingClock(Clock):
            def __call__(self):
                self.readings.append(self.now)
                if len(self.readings) == 3:
                    raise SystemExit(9)
                return self.now

        clock = ExitingClock()
        port = Port(clock)
        result = Guardian(port, clock).run()
        calls = [name for name, _ in port.calls]
        self.assertEqual(calls.count("close_fake"), 1)
        self.assertEqual(calls.count("settle_owned"), 1)
        self.assertEqual([args[0] for name, args in port.calls if name == "settle_owned"], [None])
        self.assertFalse(result.qualification_candidate)
        self.assertFalse(result.return_allowed)
        self.assertTrue(result.retain_required)

    def test_late_preclose_receipt_is_preserved_as_failed_evidence(self):
        port, result = self.run_guardian(advances={"pre_close": 6.0})
        self.assertIn("pre_close:invalid_or_late", result.reasons)
        self.assertFalse(result.qualification_candidate)
        self.assertTrue(result.return_allowed)
        self.assertEqual([name for name, _ in port.calls].count("close_fake"), 1)

    def test_wrong_boot_or_unknown_role_preserves_failure_but_collects_all_roles(self):
        observations = {role: Observation(role, BOOT, IDENTITIES[role], 0.0, 0.0,
                                          "dead", False) for role in ROLES}
        observations["writer"] = Observation("writer", "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
                                              IDENTITIES["writer"], 0.0, 0.0,
                                              "dead", False)
        port, result = self.run_guardian(observations=observations)
        self.assertFalse(result.qualification_candidate)
        self.assertTrue(result.return_allowed)
        self.assertEqual([args[0] for name, args in port.calls if name == "observe"], list(ROLES))
        self.assertTrue(any("unordered_or_unresolved" in reason for reason in result.reasons))

    def test_known_not_owned_close_is_invalid_when_roles_were_enrolled(self):
        port, result = self.run_guardian(close=FakeClose("known_not_owned"))
        self.assertFalse(result.qualification_candidate)
        self.assertFalse(result.return_allowed)
        self.assertTrue(result.retain_required)

    def test_known_not_acquired_can_return_only_with_positive_full_custody(self):
        port, result = self.run_guardian(
            admission=Admission(None), close=FakeClose("known_not_owned"),
            final=FinalCustody(BOOT, True, True, True, 0.0, True))
        self.assertNotIn("read_input", [name for name, _ in port.calls])
        self.assertNotIn("observe", [name for name, _ in port.calls])
        self.assertTrue(result.return_allowed)
        self.assertFalse(result.qualification_candidate)

    def test_extreme_clock_value_forces_nonblocking_settlement(self):
        clock = Clock(float(2**53))
        port = Port(clock)
        result = Guardian(port, clock).run()
        settlement = [args[0] for name, args in port.calls if name == "settle_owned"]
        self.assertEqual(settlement, [None])
        self.assertEqual([name for name, _ in port.calls].count("close_fake"), 1)
        self.assertFalse(result.return_allowed)
        self.assertTrue(result.retain_required)

    def test_expired_or_invalid_clock_uses_single_nonblocking_settlement_attempt(self):
        class ExpiredClock(Clock):
            def __call__(self):
                self.readings.append(self.now)
                if len(self.readings) > 2:
                    return float("nan")
                return self.now

        clock = ExpiredClock()
        port = Port(clock)
        result = Guardian(port, clock).run()
        names = [name for name, _ in port.calls]
        self.assertEqual(names.count("close_fake"), 1)
        self.assertEqual(names.count("settle_owned"), 1)
        settlement = [args[0] for name, args in port.calls if name == "settle_owned"]
        self.assertEqual(settlement, [None])
        self.assertFalse(result.qualification_candidate)
        self.assertTrue(result.retain_required)


if __name__ == "__main__":
    unittest.main()
