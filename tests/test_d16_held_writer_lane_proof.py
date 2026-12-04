"""Pure synthetic tests for inner lane proof framing and wrapper composition."""

import hashlib
import json
import unittest
from dataclasses import replace

from d16_runtime.held_writer_collector import Result
from d16_runtime.held_writer_lane import (
    ClaimState, Disposition, FileIdentity, LaneBinding, OriginalWait,
    ProcessIdentity,
)
from d16_runtime.held_writer_lane_proof import (
    CollectorChainIdentity, ExpectedProof, InnerPayload, TransportObservation, compose_release,
    decode_payload, encode_payload,
)
from d16_runtime.held_writer_supervisor import FinalReceipt
from d16_runtime.policy import CustodyError


BOOT = "12345678-1234-4234-8234-123456789abc"
PACKET = "a" * 64
NONCE = "0123456789abcdef0123456789abcdef"
CASE_NONCE = "fedcba9876543210fedcba9876543210"
CLAIM_PATH = "/private/tmp/d16-case/claim"
HOLDER_BYTES = b"nonce=0123456789abcdef0123456789abcdef\n"
SOURCES = (("/private/tmp/d16-case/inner.py", "b" * 64),
           ("/private/tmp/d16-case/protocol.py", "c" * 64))


def identity(pid, *, boot=BOOT, start=None, uid=503):
    return ProcessIdentity(pid, uid, start or f"start-{pid}", boot)


def result(**changes):
    values = dict(attempted=True, creation_attempted=True, acquired=True,
        bound=True, raw_valid=True, metadata_valid=True, custody_settled=True,
        ready_adverse=False, evidence_json="{}")
    values.update(changes)
    return Result(**values)


class Fixture:
    def __init__(self, disposition=Disposition.SETTLED_HEALTHY, *,
                 guardian=None, collector=None, guardian_status=None,
                 collector_status=0, roster=None, waits=None,
                 claim_bytes=b"consumed claim", claim_state=None,
                 pre_effect_settled=False, collector_absence_verified=None):
        self.wrapper = identity(100)
        self.child = identity(101)
        self.guardian_original = identity(102)
        self.collector_original = identity(103, uid=0, start="9876.123456")
        self.collector_chain_original = CollectorChainIdentity(
            self.collector_original.pid, self.child.pid, 0, BOOT,
            self.collector_original.start, "/usr/bin/sudo")
        self.binding = LaneBinding(PACKET, NONCE, self.wrapper,
            FileIdentity(1, 2), FileIdentity(1, 3), HOLDER_BYTES)
        self.disposition = disposition
        if claim_state is None:
            claim_state = (ClaimState.ABSENT_UNCONSUMED
                if disposition is Disposition.PRE_EFFECT_REFUSAL
                else ClaimState.VERIFIED_CONSUMED)
        if disposition is Disposition.PRE_EFFECT_REFUSAL:
            claim_bytes = b""
        self.payload = InnerPayload(self.binding, self.child, disposition,
            claim_state, CLAIM_PATH, claim_bytes, SOURCES, tuple(waits or ()))
        self.raw = encode_payload(self.payload)

        if guardian is None and disposition is not Disposition.PRE_EFFECT_REFUSAL:
            qualified = disposition is Disposition.SETTLED_HEALTHY
            guardian = FinalReceipt(b"authenticated guardian final", CASE_NONCE, BOOT,
                True, qualified, True)
        if guardian_status is None and guardian is not None:
            guardian_status = 0 if guardian.qualification_candidate else 76 << 8
        if roster is None:
            roster = (() if disposition is Disposition.PRE_EFFECT_REFUSAL
                      else (self.guardian_original, self.collector_original))
        if waits is None:
            waits = (() if disposition is Disposition.PRE_EFFECT_REFUSAL else (
                OriginalWait(self.guardian_original, guardian_status),
                OriginalWait(self.collector_original, collector_status),
            ))
            self.payload = InnerPayload(self.binding, self.child, disposition,
                claim_state, CLAIM_PATH, claim_bytes, SOURCES, tuple(waits))
            self.raw = encode_payload(self.payload)
        if collector is None and disposition is not Disposition.PRE_EFFECT_REFUSAL:
            collector = result(ready_adverse=disposition is Disposition.SETTLED_FAILED)
        if collector_absence_verified is None:
            collector_absence_verified = disposition is Disposition.PRE_EFFECT_REFUSAL
        allowed = tuple((item, (wait.raw_status,)) for item in roster
                        for wait in waits if wait.identity == item)
        self.expected = ExpectedProof(self.payload, tuple(roster), guardian,
            collector, collector_absence_verified, pre_effect_settled,
            allowed, None if disposition is Disposition.PRE_EFFECT_REFUSAL
                else self.guardian_original,
            None if disposition is Disposition.PRE_EFFECT_REFUSAL
                or collector is None else self.collector_original,
            None if disposition is Disposition.PRE_EFFECT_REFUSAL else CASE_NONCE,
            None if disposition is Disposition.PRE_EFFECT_REFUSAL or collector is None
                else self.collector_chain_original)

    def transport(self, *, child_wait=None, stdout=None, stderr=b"",
                  stdout_eof_ns=10, stderr_eof_ns=11, reap_ns=12,
                  clock_domain="registered-monotonic-ns"):
        marker = (b"D16-HELD-LANE " + NONCE.encode() + b" "
                  + hashlib.sha256(self.raw).hexdigest().encode() + b"\n")
        return TransportObservation(
            child_wait or OriginalWait(self.child, self.disposition.value << 8),
            marker if stdout is None else stdout, stderr,
            stdout_eof_ns, stderr_eof_ns, reap_ns, clock_domain)


class LaneProofTests(unittest.TestCase):
    def test_encode_decode_round_trip_exact_bound_payload_and_claim_bytes(self):
        fixture = Fixture()
        decoded = decode_payload(fixture.raw, fixture.expected)
        self.assertEqual(decoded, fixture.payload)
        self.assertEqual(decoded.claim_bytes, b"consumed claim")
        self.assertEqual(encode_payload(decoded), fixture.raw)
        self.assertNotEqual(fixture.expected.expected_case_nonce, fixture.binding.nonce)
        self.assertEqual(fixture.expected.collector_original.uid, 0)
        self.assertEqual(fixture.expected.collector_chain_original.parent, fixture.child.pid)

    def test_compose_appends_only_actual_inner_wait_after_both_eof(self):
        fixture = Fixture()
        observation = fixture.transport()
        proof = compose_release(fixture.raw, observation, fixture.expected,
                                clock_domain=observation.clock_domain)
        self.assertEqual(proof.binding, fixture.binding)
        self.assertEqual(proof.child, fixture.child)
        self.assertEqual(proof.digest, hashlib.sha256(fixture.raw).hexdigest())
        self.assertEqual(proof.required_originals,
                         fixture.expected.required_originals + (fixture.child,))
        self.assertEqual(proof.original_waits,
                         fixture.payload.original_waits + (observation.child_wait,))
        self.assertEqual(proof.original_waits[-1], observation.child_wait)
        self.assertIs(type(proof.required_originals), tuple)
        self.assertIs(type(proof.original_waits), tuple)
        self.assertIs(type(proof.claim), ClaimState)
        self.assertIs(type(fixture.payload.claim_bytes), bytes)
        self.assertNotIn(fixture.child, fixture.expected.required_originals)

    def test_positive_settled_adverse_and_pre_effect_refusal_are_distinct(self):
        for disposition in (Disposition.SETTLED_FAILED, Disposition.PRE_EFFECT_REFUSAL):
            with self.subTest(disposition=disposition):
                fixture = Fixture(disposition, pre_effect_settled=(
                    disposition is Disposition.PRE_EFFECT_REFUSAL))
                proof = compose_release(fixture.raw, fixture.transport(),
                    fixture.expected, clock_domain="registered-monotonic-ns")
                self.assertEqual(proof.disposition, disposition)
                self.assertEqual(proof.claim, fixture.payload.claim)
                self.assertEqual(len(proof.original_waits), len(fixture.payload.original_waits) + 1)

    def test_transport_requires_exact_marker_empty_stderr_eof_order_and_normal_status(self):
        bad = (
            {"stdout": b"D16-HELD-LANE " + NONCE.encode() + b"\n"},
            {"stderr": b"warning"},
            {"stdout_eof_ns": 12, "stderr_eof_ns": 11, "reap_ns": 12},
            {"stdout_eof_ns": 0},
            {"clock_domain": "different-clock"},
            {"child_wait": OriginalWait(identity(101), 81 << 8)},
            {"child_wait": OriginalWait(identity(101), 80 << 8 | 2)},
            {"child_wait": OriginalWait(identity(101), 2)},
        )
        for changes in bad:
            with self.subTest(changes=changes):
                fixture = Fixture()
                with self.assertRaises(CustodyError):
                    compose_release(fixture.raw, fixture.transport(**changes),
                        fixture.expected, clock_domain="registered-monotonic-ns")

    def test_payload_and_independent_expected_binding_mismatches_refuse(self):
        fixture = Fixture()
        data = json.loads(fixture.raw)
        data["nonce"] = "f" * 32
        altered = json.dumps(data, sort_keys=True, separators=(",", ":")).encode()
        with self.assertRaises(CustodyError):
            decode_payload(altered, fixture.expected)

        duplicate = fixture.raw[:-1] + b',"nonce":"' + NONCE.encode() + b'"}'
        with self.assertRaises(CustodyError):
            decode_payload(duplicate, fixture.expected)

        altered_expected = Fixture()
        altered_expected.expected = replace(altered_expected.expected,
            guardian=FinalReceipt(b"wrong nonce", "f" * 32, BOOT, True, True, True))
        with self.assertRaises(CustodyError):
            decode_payload(altered_expected.raw, altered_expected.expected)

    def test_original_roster_must_be_complete_unique_and_exclude_self_or_foreign(self):
        fixture = Fixture()
        bad_expected = (
            replace(fixture.expected,
                    required_originals=fixture.expected.required_originals[:-1]),
            replace(fixture.expected, required_originals=fixture.expected.required_originals +
                    (fixture.expected.required_originals[0],)),
            replace(fixture.expected, required_originals=fixture.expected.required_originals +
                    (identity(104),)),
        )
        for expected in bad_expected:
            with self.subTest(expected=expected.required_originals):
                with self.assertRaises(CustodyError):
                    decode_payload(fixture.raw, expected)

        self_referenced = InnerPayload(fixture.binding, fixture.child,
            fixture.disposition, fixture.payload.claim, CLAIM_PATH,
            fixture.payload.claim_bytes, SOURCES,
            fixture.payload.original_waits + (OriginalWait(fixture.child, 0),))
        with self.assertRaises(CustodyError):
            encode_payload(self_referenced)

        wrapper_referenced = InnerPayload(fixture.binding, fixture.child,
            fixture.disposition, fixture.payload.claim, CLAIM_PATH,
            fixture.payload.claim_bytes, SOURCES,
            fixture.payload.original_waits + (OriginalWait(fixture.wrapper, 0),))
        with self.assertRaises(CustodyError):
            encode_payload(wrapper_referenced)

        duplicated_wait = InnerPayload(fixture.binding, fixture.child,
            fixture.disposition, fixture.payload.claim, CLAIM_PATH,
            fixture.payload.claim_bytes, SOURCES,
            fixture.payload.original_waits + (fixture.payload.original_waits[0],))
        with self.assertRaises(CustodyError):
            encode_payload(duplicated_wait)

    def test_guardian_collector_and_status_authority_are_independent(self):
        fixture = Fixture()
        incomplete_guardian = replace(fixture.expected, guardian=None)
        with self.assertRaises(CustodyError):
            decode_payload(fixture.raw, incomplete_guardian)

        missing_collector = replace(fixture.expected, collector=None)
        with self.assertRaises(CustodyError):
            decode_payload(fixture.raw, missing_collector)

        mismatched_guardian = replace(fixture.expected,
            allowed_raw_statuses=tuple((who, (1,)) if who == fixture.guardian_original else entry
                for entry in fixture.expected.allowed_raw_statuses for who in (entry[0],)))
        with self.assertRaises(CustodyError):
            decode_payload(fixture.raw, mismatched_guardian)

    def test_case_nonce_and_exact_collector_origin_are_required(self):
        fixture = Fixture()
        changed_guardian = replace(fixture.expected.guardian, nonce=NONCE)
        invalid_expected = (
            replace(fixture.expected, expected_case_nonce=None),
            replace(fixture.expected, expected_case_nonce=NONCE),
            replace(fixture.expected, guardian=changed_guardian),
            replace(fixture.expected, collector_chain_original=None),
            replace(fixture.expected, collector_chain_original=replace(
                fixture.collector_chain_original, pid=999)),
            replace(fixture.expected, collector_chain_original=replace(
                fixture.collector_chain_original, parent=fixture.wrapper.pid)),
            replace(fixture.expected, collector_chain_original=replace(
                fixture.collector_chain_original, uid=503)),
            replace(fixture.expected, collector_chain_original=replace(
                fixture.collector_chain_original, boot="other-boot")),
            replace(fixture.expected, collector_chain_original=replace(
                fixture.collector_chain_original, start="bad-start")),
            replace(fixture.expected, collector_chain_original=replace(
                fixture.collector_chain_original, path="/private/sudo")),
        )
        for expected in invalid_expected:
            with self.subTest(expected=expected):
                with self.assertRaises(CustodyError): decode_payload(fixture.raw, expected)

    def test_guardian_nonce_and_boot_require_real_strings(self):
        class PermissiveEqual:
            def __eq__(self, _other):
                return True

        fixture = Fixture()
        for field in ("nonce", "boot"):
            guardian = replace(fixture.expected.guardian, **{field: PermissiveEqual()})
            expected = replace(fixture.expected, guardian=guardian)
            with self.subTest(field=field):
                with self.assertRaises(CustodyError): decode_payload(fixture.raw, expected)

    def test_collector_boot_and_path_require_real_string_types(self):
        class PermissiveEqual:
            def __eq__(self, _other):
                return True

        fixture = Fixture()
        for change in (dict(boot=PermissiveEqual()), dict(path=PermissiveEqual())):
            expected = replace(fixture.expected,
                collector_chain_original=replace(fixture.collector_chain_original, **change))
            with self.subTest(field=tuple(change)):
                with self.assertRaises(CustodyError): decode_payload(fixture.raw, expected)

    def test_root_wait_role_count_absence_and_uid_503_collector_refuse(self):
        fixture = Fixture()
        wrong_guardian_role = replace(fixture.expected,
                                      guardian_original=fixture.collector_original)
        with self.assertRaises(CustodyError): decode_payload(fixture.raw, wrong_guardian_role)

        missing_root = replace(fixture.expected,
                                collector_original=identity(103, start="9876.123456"))
        with self.assertRaises(CustodyError): decode_payload(fixture.raw, missing_root)

        root_guardian = identity(102, uid=0, start="4567.123456")
        two_root_payload = InnerPayload(fixture.binding, fixture.child,
            fixture.disposition, fixture.payload.claim, CLAIM_PATH,
            fixture.payload.claim_bytes, SOURCES,
            (OriginalWait(root_guardian, 0),
             OriginalWait(fixture.collector_original, 0)))
        with self.assertRaises(CustodyError): encode_payload(two_root_payload)

        user_collector = identity(103, uid=503, start="9876.123456")
        payload = InnerPayload(fixture.binding, fixture.child, fixture.disposition,
            fixture.payload.claim, CLAIM_PATH, fixture.payload.claim_bytes, SOURCES,
            (OriginalWait(fixture.guardian_original, 0), OriginalWait(user_collector, 0)))
        raw = encode_payload(payload)
        roster = (fixture.guardian_original, user_collector)
        bad_user_collector = replace(fixture.expected, payload=payload,
            required_originals=roster, collector_original=user_collector,
            collector_chain_original=CollectorChainIdentity(user_collector.pid,
                fixture.child.pid, 503, BOOT, user_collector.start, "/usr/bin/sudo"),
            allowed_raw_statuses=((fixture.guardian_original, (0,)), (user_collector, (0,))))
        with self.assertRaises(CustodyError): decode_payload(raw, bad_user_collector)

    def test_settled_failed_no_collector_requires_no_fabricated_root_or_guardian(self):
        guardian = identity(202)
        child = identity(201)
        binding = LaneBinding(PACKET, NONCE, identity(200),
            FileIdentity(1, 2), FileIdentity(1, 3), HOLDER_BYTES)
        payload = InnerPayload(binding, child, Disposition.SETTLED_FAILED,
            ClaimState.VERIFIED_CONSUMED, CLAIM_PATH, b"consumed claim", SOURCES,
            (OriginalWait(guardian, 76 << 8),))
        raw = encode_payload(payload)
        final = FinalReceipt(b"authenticated failed guardian", CASE_NONCE, BOOT,
                             True, False, True)
        expected = ExpectedProof(payload, (guardian,), final, None, True, False,
                                 ((guardian, (76 << 8,)),), guardian, None, CASE_NONCE, None)
        self.assertEqual(decode_payload(raw, expected), payload)

        fabricated_root = identity(203, uid=0, start="9877.000001")
        root_payload = replace(payload, original_waits=payload.original_waits +
                               (OriginalWait(fabricated_root, 0),))
        root_expected = replace(expected, payload=root_payload,
            required_originals=(guardian, fabricated_root),
            allowed_raw_statuses=((guardian, (76 << 8,)), (fabricated_root, (0,))))
        with self.assertRaises(CustodyError):
            decode_payload(encode_payload(root_payload), root_expected)

        root_guardian = identity(202, uid=0, start="9878.000001")
        guardian_payload = replace(payload,
            original_waits=(OriginalWait(root_guardian, 76 << 8),))
        root_only = replace(expected, payload=guardian_payload,
            required_originals=(root_guardian,), guardian_original=root_guardian,
            allowed_raw_statuses=((root_guardian, (76 << 8,)),))
        with self.assertRaises(CustodyError):
            decode_payload(encode_payload(guardian_payload), root_only)

    def test_pre_effect_82_refuses_root_metadata_and_stray_case_or_chain_expectations(self):
        fixture = Fixture(Disposition.PRE_EFFECT_REFUSAL, pre_effect_settled=True)
        for expected in (
            replace(fixture.expected, expected_case_nonce=CASE_NONCE),
            replace(fixture.expected, collector_chain_original=fixture.collector_chain_original),
        ):
            with self.assertRaises(CustodyError): decode_payload(fixture.raw, expected)

        root = identity(303, uid=0, start="9879.000001")
        payload = replace(fixture.payload, original_waits=(OriginalWait(root, 0),))
        expected = replace(fixture.expected, payload=payload, required_originals=(root,),
            allowed_raw_statuses=((root, (0,)),))
        with self.assertRaises(CustodyError): decode_payload(encode_payload(payload), expected)

    def test_pre_effect_requires_absent_claim_and_settled_roster(self):
        fixture = Fixture(Disposition.PRE_EFFECT_REFUSAL,
                          pre_effect_settled=True)
        proof = compose_release(fixture.raw, fixture.transport(), fixture.expected,
                                clock_domain="registered-monotonic-ns")
        self.assertEqual(proof.claim, ClaimState.ABSENT_UNCONSUMED)
        self.assertEqual(proof.original_waits[-1].identity, fixture.child)

        unresolved = ExpectedProof(fixture.payload, (), None, None, True, False, ())
        with self.assertRaises(CustodyError):
            decode_payload(fixture.raw, unresolved)

        # Authenticated pre-effect work may own metadata children; each invoked
        # original must appear in both the payload and the independent registry.
        meta = identity(104)
        payload = InnerPayload(fixture.binding, fixture.child,
            Disposition.PRE_EFFECT_REFUSAL, ClaimState.ABSENT_UNCONSUMED,
            CLAIM_PATH, b"", SOURCES, (OriginalWait(meta, 2),))
        raw = encode_payload(payload)
        expected = ExpectedProof(payload, (meta,), None, None, True, True,
                                 ((meta, (2,)),))
        self.assertEqual(decode_payload(raw, expected), payload)
        missing = ExpectedProof(payload, (), None, None, True, True, ())
        with self.assertRaises(CustodyError):
            decode_payload(raw, missing)


if __name__ == "__main__":
    unittest.main()
