"""Fake-port sequencing tests for the D16 foreground owner handoff."""

import unittest
from contextlib import contextmanager
from dataclasses import FrozenInstanceError
from unittest.mock import patch

from d16_runtime.held_guardian import Guardian
from d16_runtime.held_guardian_receipts import Result as GuardianResult
import d16_runtime.held_writer_owner_handoff as owner_module
from d16_runtime.held_writer_owner_handoff import (
    AuthResult, CacheResult, Classification, ClaimResult, Context, GateResult,
    Envelope, Handoff, Initialized, InnerSpec, LaneResult, OwnedStatus, Ports,
    ProofCandidate, RoleBinding, ValidatedProof, VerifiedProof,
)
from d16_runtime.held_writer_supervisor import Outcome as SupervisorOutcome, Supervisor
from d16_runtime.policy import CustodyError


class SyntheticSupervisor:
    def __init__(self, *_args, **_kwargs):
        self.result = None
        self.events = None
        self.run_failure = None

    def run(self):
        self.events.append(("supervisor_run", ()))
        if self.run_failure is not None:
            raise self.run_failure
        return self.result


class SyntheticGuardian:
    def __init__(self, *_args, **_kwargs):
        self.result = GuardianResult((), (), False, True, False)
        self.events = None
        self.run_failure = None

    def run(self):
        self.events.append(("guardian_run", ()))
        if self.run_failure is not None:
            raise self.run_failure
        return self.result


@contextmanager
def patched_roles():
    """Patch module class pins and their method pins together for fake role runs."""
    with patch.object(owner_module, "Supervisor", SyntheticSupervisor), \
         patch.object(owner_module, "_SUPERVISOR_RUN", SyntheticSupervisor.run), \
         patch.object(owner_module, "Guardian", SyntheticGuardian), \
         patch.object(owner_module, "_GUARDIAN_RUN", SyntheticGuardian.run):
        yield


class Harness:
    def __init__(self, *, overrides=None, cache_class=Classification.ACCEPTED,
                 cache_status=0, cache_effect=None, auth_class=Classification.ACCEPTED,
                 auth_status=0, supervisor_kind="confirmed"):
        self.context = Context(object())
        self.envelope = Envelope(self.context, b"authenticated-original-envelope")
        self.events = []
        self.overrides = dict(overrides or {})
        self.auth_original, self.auth_receipt = object(), object()
        self.auth = AuthResult(self.context, auth_class,
            OwnedStatus(self.auth_original, auth_status, self.auth_receipt, self.context))
        self.cache_original, self.cache_receipt = object(), object()
        cache_status_receipt = OwnedStatus(self.cache_original, cache_status,
                                           self.cache_receipt, self.context)
        self.cache = CacheResult(self.context, cache_class, cache_status_receipt,
                                 cache_effect)
        self.raw_supervisor = SupervisorOutcome(supervisor_kind, (), object(), (), None,
                                                False, None)
        self.raw_lane = object()
        self.proof_code = None
        self.publication = object()
        self.handoff = None

        def call(name, default):
            def invoke(*args):
                self.events.append((name, args))
                selected = self.overrides.get(name, default)
                if isinstance(selected, BaseException):
                    raise selected
                return selected(*args) if callable(selected) else selected
            return invoke

        gate = lambda *_: GateResult(self.context, Classification.ACCEPTED, object())
        claim_original, claim_receipt = object(), object()
        self.claim_result = ClaimResult(self.context, Classification.ACCEPTED,
                                        claim_original, claim_receipt)
        self.initialized_result = Initialized(self.context, self.claim_result,
                                               Classification.ACCEPTED, object())

        def inner_spec(context, authentication):
            return InnerSpec(context, authentication, self.envelope)

        def lane(spec):
            self.last_spec = spec
            lane_proof = VerifiedProof(self.context, self.raw_lane, 80, object())
            self.last_lane_result = LaneResult(self.context, self.raw_lane, lane_proof)
            return self.last_lane_result

        def supervisor_factory(context, initialized, guard):
            self.factory_context = context
            self.factory_initialized = initialized
            self.factory_guard = guard
            role = owner_module.Supervisor(object(), spec_path="<synthetic>", expected_parent={},
                expected_boot="synthetic-boot", expected_groups=(), nonce="0" * 32)
            role.result = self.raw_supervisor
            role.events = self.events
            role.run_failure = self.overrides.get("supervisor_run")
            return RoleBinding(role, guard)

        def guardian_factory(context, envelope, guard):
            self.guardian_factory_context = context
            self.guardian_factory_envelope = envelope
            self.guardian_factory_guard = guard
            role = owner_module.Guardian(object(), lambda: 1)
            role.result = GuardianResult((), (), False, True, False)
            role.events = self.events
            role.run_failure = self.overrides.get("guardian_run")
            return RoleBinding(role, guard)

        def cache_candidate(context, cache):
            self.cache_candidate_args = (context, cache)
            self.events.append(("cache_candidate", self.cache_candidate_args))
            self.last_candidate = ProofCandidate(context, cache, 82, cache.no_claim_effect)
            return self.last_candidate

        def proof_candidate(context, raw, initialized):
            self.candidate_args = (context, raw, initialized)
            code = 80 if raw.kind == "confirmed" else 81
            self.last_candidate = ProofCandidate(context, raw, code, object())
            return self.last_candidate

        def verify_proof(context, raw, candidate, allowed):
            self.verify_args = (context, raw, candidate, allowed)
            self.events.append(("verify_proof", self.verify_args))
            proof = ValidatedProof(context, raw, candidate.code, object())
            selected = self.overrides.get("verify_proof", proof)
            if isinstance(selected, BaseException):
                raise selected
            self.last_validated = selected(*self.verify_args) if callable(selected) else selected
            return self.last_validated

        def publish(context, raw, validated):
            self.publish_args = (context, raw, validated)
            self.events.append(("publish_proof", self.publish_args))
            proof = VerifiedProof(context, raw,
                validated.code if self.proof_code is None else self.proof_code,
                self.publication)
            selected = self.overrides.get("publish_proof", proof)
            if isinstance(selected, BaseException):
                raise selected
            return selected(*self.publish_args) if callable(selected) else selected

        self.ports = Ports(
            check=call("check", gate), wrapper_gate=call("wrapper_gate", gate),
            instructions=call("instructions", lambda *_: None),
            authenticate=call("authenticate", lambda *_: self.auth),
            inner_spec=call("inner_spec", inner_spec), lane=call("lane", lane),
            inner_gate=call("inner_gate", gate),
            cache_check=call("cache_check", lambda *_: self.cache),
            cache_candidate=cache_candidate,
            claim=call("claim", lambda *_: self.claim_result),
            initialize=call("initialize", lambda *_: self.initialized_result),
            supervisor_factory=call("supervisor_factory", supervisor_factory),
            guardian_gate=call("guardian_gate", gate),
            guardian_factory=call("guardian_factory", guardian_factory),
            proof_candidate=call("proof_candidate", proof_candidate),
            verify_proof=verify_proof, publish_proof=publish)
        self.handoff = Handoff(self.ports, self.context)

    def record_role(self, name, value):
        self.events.append((name, ()))
        selected = self.overrides.get(name, value)
        if isinstance(selected, BaseException):
            raise selected
        if callable(selected):
            return selected()
        return selected


class OwnerHandoffTests(unittest.TestCase):
    def run_inner(self, harness):
        with patched_roles():
            return harness.handoff.inner(harness.envelope)

    def run_guardian(self, harness, envelope):
        with patched_roles():
            return harness.handoff.guardian(envelope)

    def test_check_is_inert_and_one_shot(self):
        h = Harness()
        outcome = h.handoff.check()
        self.assertEqual(outcome.kind, "checked")
        self.assertEqual([name for name, _ in h.events], ["check"])
        with self.assertRaises(CustodyError):
            h.handoff.wrapper()
        self.assertEqual([name for name, _ in h.events], ["check"])

    def test_wrapper_orders_gate_instructions_authentication_inner_spec_and_lane(self):
        h = Harness()
        result = h.handoff.wrapper()
        self.assertEqual(result.kind, "verified")
        self.assertEqual([name for name, _ in h.events], [
            "wrapper_gate", "instructions", "authenticate", "inner_spec", "lane"])
        spec = h.last_spec
        self.assertIs(type(spec), InnerSpec)
        self.assertIs(spec.context, h.context)
        self.assertIs(spec.authentication, h.auth)
        self.assertFalse(callable(spec.envelope))
        self.assertIs(type(spec.envelope), Envelope)
        self.assertIs(spec.envelope.context, h.context)
        self.assertEqual(spec.envelope.binding, b"authenticated-original-envelope")
        with self.assertRaises(FrozenInstanceError):
            spec.envelope.binding = b"replacement"
        with self.assertRaises(FrozenInstanceError):
            spec.context = Context(object())
        self.assertIs(result.proof, h.last_lane_result.proof)
        self.assertIs(h.handoff.raw, h.raw_lane)
        self.assertNotIn("publish_proof", [name for name, _ in h.events])
        self.assertEqual(result.code, 80)

    def test_authentication_refusal_stops_before_lane_and_no_status_claim(self):
        h = Harness(auth_class=Classification.REFUSED, auth_status=7 << 8)
        result = h.handoff.wrapper()
        self.assertEqual(result.kind, "pre-acquisition-refusal")
        self.assertEqual([name for name, _ in h.events],
                         ["wrapper_gate", "instructions", "authenticate"])
        self.assertFalse(h.handoff.lane_attempted)
        self.assertIsNone(result.code)

    def test_signal_or_unknown_auth_status_never_reaches_lane_or_publisher(self):
        for status in (15, (1 << 8) | 1, None):
            with self.subTest(status=status):
                h = Harness(auth_status=status)
                with self.assertRaises(CustodyError):
                    h.handoff.wrapper()
                names = [name for name, _ in h.events]
                self.assertNotIn("inner_spec", names)
                self.assertNotIn("lane", names)
                self.assertNotIn("publish_proof", names)

        h = Harness()
        h.overrides["authenticate"] = AuthResult(Context(object()),
            Classification.ACCEPTED, OwnedStatus(object(), 0, object(), Context(object())))
        with self.assertRaises(CustodyError):
            h.handoff.wrapper()
        self.assertNotIn("lane", [name for name, _ in h.events])

        h = Harness()
        h.overrides["authenticate"] = lambda *_: AuthResult(
            h.context, Classification.ACCEPTED,
            OwnedStatus(object(), 0, object(), Context(object())))
        with self.assertRaises(CustodyError):
            h.handoff.wrapper()
        self.assertNotIn("lane", [name for name, _ in h.events])

    def test_cache_refusal_publishes_code_82_only_with_separate_no_claim_custody(self):
        h = Harness(cache_class=Classification.REFUSED, cache_status=1 << 8,
                    cache_effect=object())
        h.proof_code = 82
        with patched_roles():
            result = self.run_inner(h)
        self.assertEqual((result.kind, result.code), ("verified", 82))
        names = [name for name, _ in h.events]
        self.assertEqual(names, ["inner_gate", "cache_check", "cache_candidate",
                                 "verify_proof", "publish_proof"])
        self.assertEqual(h.verify_args[3], (82,))
        self.assertIs(h.cache_candidate_args[0], h.context)
        self.assertIs(h.cache_candidate_args[1], h.cache)
        self.assertIs(h.verify_args[2], h.last_candidate)
        self.assertEqual(result.proof.code, 82)
        self.assertIs(h.publish_args[2], h.last_validated)
        self.assertNotIn("claim", names)
        self.assertNotIn("initialize", names)

        for code in (126, 127):
            h = Harness(cache_class=Classification.REFUSED, cache_status=code << 8,
                        cache_effect=object())
            result = self.run_inner(h)
            self.assertEqual(result.kind, "preserved")
            names = [name for name, _ in h.events]
            self.assertNotIn("cache_candidate", names)
            self.assertNotIn("verify_proof", names)
            self.assertNotIn("publish_proof", names)

        h = Harness(cache_class=Classification.REFUSED, cache_status=1 << 8,
                    cache_effect=None)
        result = self.run_inner(h)
        self.assertEqual(result.kind, "preserved")
        self.assertNotIn("verify_proof", [name for name, _ in h.events])
        self.assertNotIn("publish_proof", [name for name, _ in h.events])

        h = Harness(cache_class=Classification.REFUSED, cache_status=1 << 8,
                    cache_effect=object())
        h.proof_code = 80
        with self.assertRaises(CustodyError):
            self.run_inner(h)
        self.assertIsNone(h.handoff.proof)
        self.assertNotIn("claim", [name for name, _ in h.events])

    def test_consumed_claim_maps_only_settled_supervisor_outcomes_to_80_or_81(self):
        for kind, expected_code in (("confirmed", 80), ("adverse_settled", 81)):
            with self.subTest(kind=kind):
                h = Harness(supervisor_kind=kind)
                with patched_roles():
                    result = self.run_inner(h)
                self.assertEqual((result.kind, result.code), ("verified", expected_code))
                names = [name for name, _ in h.events]
                self.assertEqual(names[-3:], ["proof_candidate", "verify_proof", "publish_proof"])
                self.assertIs(h.candidate_args[0], h.context)
                self.assertIs(h.candidate_args[1], h.raw_supervisor)
                self.assertIs(h.verify_args[2], h.last_candidate)
                self.assertIs(h.publish_args[2], h.last_validated)
                self.assertIs(result.proof.result, h.raw_supervisor)
                self.assertEqual(result.proof.code, expected_code)

        for kind in ("pre_effect_refusal", "unresolved", "unknown"):
            with self.subTest(kind=kind):
                h = Harness(supervisor_kind=kind)
                with patched_roles():
                    result = self.run_inner(h)
                self.assertEqual(result.kind, "preserved")
                self.assertIsNone(result.code)
                names = [name for name, _ in h.events]
                self.assertNotIn("proof_candidate", names)
                self.assertNotIn("verify_proof", names)
                self.assertNotIn("publish_proof", names)

    def test_cache_signal_unknown_and_error_do_not_claim_or_publish(self):
        for status in (15, None):
            with self.subTest(status=status):
                h = Harness(cache_status=status)
                with self.assertRaises(CustodyError):
                    self.run_inner(h)
                names = [name for name, _ in h.events]
                self.assertNotIn("claim", names)
                self.assertNotIn("initialize", names)
                self.assertNotIn("publish_proof", names)

    def test_claim_and_initializer_must_be_complete_before_supervisor_factory(self):
        h = Harness(overrides={"claim": ClaimResult(Context(object()),
            Classification.ACCEPTED, object(), object())})
        with self.assertRaises(CustodyError):
            self.run_inner(h)
        self.assertNotIn("initialize", [name for name, _ in h.events])
        self.assertNotIn("supervisor_factory", [name for name, _ in h.events])

        h = Harness()
        h.overrides["claim"] = lambda *_: ClaimResult(
            h.context, Classification.ACCEPTED, object(), None)
        with self.assertRaises(CustodyError):
            self.run_inner(h)
        self.assertNotIn("initialize", [name for name, _ in h.events])

        h = Harness()
        h.overrides["initialize"] = lambda *_: Initialized(
            h.context, h.claim_result, Classification.ACCEPTED, None)
        with self.assertRaises(CustodyError):
            self.run_inner(h)
        self.assertNotIn("supervisor_factory", [name for name, _ in h.events])

    def test_supervisor_and_guardian_factories_are_separate_and_context_bound(self):
        h = Harness()
        inner = self.run_inner(h)
        self.assertEqual((inner.kind, inner.code), ("verified", 80))
        self.assertIs(inner.raw, h.raw_supervisor)
        self.assertEqual([name for name, _ in h.events], [
            "inner_gate", "cache_check", "claim", "initialize",
            "supervisor_factory", "supervisor_run", "proof_candidate",
            "verify_proof", "publish_proof"])
        self.assertIs(h.factory_context, h.context)
        self.assertIs(h.factory_initialized, h.initialized_result)
        self.assertIs(h.factory_guard, h.handoff)
        self.assertIs(type(h.handoff.role), SyntheticSupervisor)
        with self.assertRaises(CustodyError):
            self.run_inner(h)

        h = Harness()
        envelope = h.envelope
        guardian = self.run_guardian(h, envelope)
        self.assertEqual(guardian.kind, "guardian-observed")
        self.assertEqual([name for name, _ in h.events], [
            "guardian_gate", "guardian_factory", "guardian_run"])
        self.assertIs(h.guardian_factory_context, h.context)
        self.assertIs(h.guardian_factory_envelope, envelope)
        self.assertIs(h.guardian_factory_guard, h.handoff)
        self.assertIs(type(h.handoff.role), SyntheticGuardian)
        before = len(h.events)
        with self.assertRaises(CustodyError):
            self.run_guardian(h, envelope)
        self.assertEqual(len(h.events), before)

    def test_envelope_requires_exact_context_and_type_before_effects(self):
        for envelope in (Envelope(Context(object()), b"valid-but-wrong-context"),
                         b"raw-envelope", object()):
            with self.subTest(envelope=envelope):
                h = Harness()
                with self.assertRaises(CustodyError):
                    h.handoff.inner(envelope)
                self.assertEqual(h.events, [])

                h = Harness()
                with self.assertRaises(CustodyError):
                    h.handoff.guardian(envelope)
                self.assertEqual(h.events, [])

    def test_instance_run_shadowing_is_rejected_on_original_pinned_classes(self):
        h = Harness()

        def supervisor_factory(_context, _initialized, guard):
            role = Supervisor(object(), spec_path="<synthetic>", expected_parent={},
                expected_boot="synthetic-boot", expected_groups=(), nonce="0" * 32)
            role.run = lambda: h.raw_supervisor
            return RoleBinding(role, guard)

        h.overrides["supervisor_factory"] = supervisor_factory
        with self.assertRaises(CustodyError):
            h.handoff.inner(h.envelope)
        self.assertNotIn("supervisor_run", [name for name, _ in h.events])
        self.assertNotIn("publish_proof", [name for name, _ in h.events])

        h = Harness()

        def guardian_factory(_context, _envelope, guard):
            role = Guardian(object(), lambda: 1)
            role.run = lambda: GuardianResult((), (), False, True, False)
            return RoleBinding(role, guard)

        h.overrides["guardian_factory"] = guardian_factory
        with self.assertRaises(CustodyError):
            h.handoff.guardian(h.envelope)
        self.assertNotIn("guardian_run", [name for name, _ in h.events])

    def test_nested_interruption_latch_and_lane_interruption_prevent_later_effects(self):
        h = Harness()
        first = KeyboardInterrupt("first interruption")

        def nested_conversion(*_args):
            try:
                h.handoff.call(lambda: (_ for _ in ()).throw(first))
            except BaseException:
                raise RuntimeError("callback converted interruption")

        h.overrides["cache_check"] = nested_conversion
        with self.assertRaises(KeyboardInterrupt) as raised:
            h.handoff.inner(h.envelope)
        self.assertIs(raised.exception, first)
        self.assertIs(h.handoff.interruption, first)
        names = [name for name, _ in h.events]
        self.assertNotIn("cache_candidate", names)
        self.assertNotIn("claim", names)
        self.assertNotIn("verify_proof", names)
        self.assertNotIn("publish_proof", names)

        h = Harness(overrides={"lane": KeyboardInterrupt("lane interrupted")})
        with self.assertRaisesRegex(KeyboardInterrupt, "lane interrupted"):
            h.handoff.wrapper()
        interruption = h.handoff.interruption
        self.assertIsInstance(interruption, KeyboardInterrupt)
        names = [name for name, _ in h.events]
        self.assertEqual(names, ["wrapper_gate", "instructions", "authenticate",
                                 "inner_spec", "lane"])
        self.assertNotIn("publish_proof", names)
        with self.assertRaises(KeyboardInterrupt) as raised:
            h.handoff.check_interruption()
        self.assertIs(raised.exception, interruption)

    def test_wrong_role_class_or_guard_refuses_without_publishing(self):
        h = Harness(overrides={"supervisor_factory": RoleBinding(object(), object())})
        with self.assertRaises(CustodyError):
            self.run_inner(h)
        self.assertNotIn("supervisor_run", [name for name, _ in h.events])
        self.assertNotIn("publish_proof", [name for name, _ in h.events])

        h = Harness(overrides={"guardian_factory": RoleBinding(object(), object())})
        with self.assertRaises(CustodyError):
            self.run_guardian(h, h.envelope)
        self.assertNotIn("guardian_run", [name for name, _ in h.events])

        h = Harness()
        def wrong_guard(context, initialized, _guard):
            role = Supervisor(object(), spec_path="<synthetic>", expected_parent={},
                expected_boot="synthetic-boot", expected_groups=(), nonce="0" * 32)
            return RoleBinding(role, object())
        h.overrides["supervisor_factory"] = wrong_guard
        with self.assertRaises(CustodyError):
            self.run_inner(h)
        self.assertNotIn("supervisor_run", [name for name, _ in h.events])

    def test_wrapper_requires_already_published_exact_lane_proof_without_republishing(self):
        for proof in (VerifiedProof(Context(object()), object(), 80, object()),
                      VerifiedProof(None, object(), 80, object()),
                      VerifiedProof(None, None, 82, object()),
                      VerifiedProof(None, None, 83, object()),
                      VerifiedProof(None, None, 80, None)):
            with self.subTest(proof=proof):
                h = Harness()
                h.overrides["lane"] = lambda _spec, proof=proof: LaneResult(
                    h.context, h.raw_lane, proof)
                with self.assertRaises(CustodyError):
                    h.handoff.wrapper()
                self.assertIsNone(h.handoff.proof)
                self.assertIs(h.handoff.raw, h.raw_lane)
                self.assertNotIn("publish_proof", [name for name, _ in h.events])

        h = Harness()
        h.overrides["lane"] = lambda _spec: LaneResult(h.context, h.raw_lane, None)
        result = h.handoff.wrapper()
        self.assertEqual(result.kind, "preserved")
        self.assertIsNone(result.code)
        self.assertNotIn("publish_proof", [name for name, _ in h.events])

    def test_candidate_verifier_and_publisher_are_distinct_gates(self):
        h = Harness(overrides={"proof_candidate": ProofCandidate(
            Context(object()), object(), 80, object())})
        with self.assertRaises(CustodyError):
            self.run_inner(h)
        self.assertNotIn("verify_proof", [name for name, _ in h.events])
        self.assertNotIn("publish_proof", [name for name, _ in h.events])

        h = Harness()
        h.overrides["proof_candidate"] = lambda context, raw, _initialized: (
            ProofCandidate(context, raw, 81, object()))
        with self.assertRaises(CustodyError):
            self.run_inner(h)
        self.assertNotIn("verify_proof", [name for name, _ in h.events])

        h = Harness(overrides={"verify_proof": None})
        result = self.run_inner(h)
        self.assertEqual(result.kind, "preserved")
        self.assertIsNone(result.code)
        self.assertNotIn("publish_proof", [name for name, _ in h.events])

        for validated in (object(), ValidatedProof(Context(object()), None, 80, object()),
                          ValidatedProof(None, None, 80, object()),
                          ValidatedProof(None, None, 81, None)):
            with self.subTest(validated=validated):
                h = Harness(overrides={"verify_proof": validated})
                with self.assertRaises(CustodyError):
                    self.run_inner(h)
                self.assertNotIn("publish_proof", [name for name, _ in h.events])
                self.assertIsNone(h.handoff.proof)

        h = Harness(overrides={"publish_proof": None})
        result = self.run_inner(h)
        self.assertEqual(result.kind, "preserved")
        self.assertIsNone(result.code)
        self.assertIsNone(h.handoff.proof)

        h = Harness()
        h.overrides["publish_proof"] = lambda context, raw, validated: VerifiedProof(
            context, raw, validated.code + 1, object())
        with self.assertRaises(CustodyError):
            self.run_inner(h)
        self.assertIsNone(h.handoff.proof)

    def test_interruption_or_low_byte_alias_never_publishes_or_returns_release_code(self):
        for status in (15, (80 << 8) | 1, (82 << 8) | 1, None):
            with self.subTest(status=status):
                h = Harness(cache_class=Classification.REFUSED, cache_status=status,
                            cache_effect=object())
                with self.assertRaises(CustodyError):
                    self.run_inner(h)
                names = [name for name, _ in h.events]
                self.assertNotIn("claim", names)
                self.assertNotIn("verify_proof", names)
                self.assertNotIn("publish_proof", names)
                self.assertIsNone(h.handoff.proof)

        h = Harness(overrides={"supervisor_run": KeyboardInterrupt("inner interrupted")})
        with self.assertRaises(KeyboardInterrupt):
            self.run_inner(h)
        names = [name for name, _ in h.events]
        self.assertNotIn("proof_candidate", names)
        self.assertNotIn("verify_proof", names)
        self.assertNotIn("publish_proof", names)
        self.assertIsNone(h.handoff.proof)
        self.assertIsNone(h.handoff.refusal)

        h = Harness(overrides={"publish_proof": KeyboardInterrupt("publisher interrupted")})
        with self.assertRaises(KeyboardInterrupt):
            self.run_inner(h)
        self.assertIsNotNone(h.handoff.interruption)
        self.assertIsNone(h.handoff.proof)
        self.assertIsNone(h.handoff.refusal)


if __name__ == "__main__":
    unittest.main()
