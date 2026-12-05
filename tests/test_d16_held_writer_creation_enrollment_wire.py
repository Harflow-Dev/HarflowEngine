"""Fake-only tests for the structural creation/enrollment carrier."""

from copy import deepcopy
from dataclasses import FrozenInstanceError, replace
import ast
import hashlib
import json
from pathlib import Path
import unittest
from unittest.mock import patch

from d16_runtime import held_writer_creation_enrollment_wire as enrollment_wire
from d16_runtime import held_writer_guardian_late_projection as late_projection_wire
from d16_runtime import held_writer_guardian_transport_codec as transport_codec
from d16_runtime.held_writer_guardian_late_projection import (
    EnrollmentIdentity, LateGuardianTransportProjection,
)
from d16_runtime.policy import CustodyError
from tests.test_d16_held_writer_creation_facts import ATTEMPT, prepared_projection
from tests.test_d16_held_writer_creation_wire import _reopened
from tests.test_d16_held_writer_guardian_late_projection import (
    PINNED_GUARDIAN_EXECUTABLE, late_fixture,
)


GUARDIAN = PINNED_GUARDIAN_EXECUTABLE


def _wire(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":"),
                      ensure_ascii=True, allow_nan=False).encode("ascii")


def _late_for_creation(creation, *, adverse=False):
    """Run the real late projector on its existing synthetic owned host graph."""
    status = (76 << 8) if adverse else 0
    late, host, outcome, prior_expected = late_fixture(
        status, unknown_clock=adverse,
        guardian_executable=PINNED_GUARDIAN_EXECUTABLE)
    expected = deepcopy(prior_expected)
    expected.update(packet=creation["packet_sha256"], attempt=creation["attempt"],
        lane_nonce=creation["lane_nonce"], case_nonce=creation["case_nonce"],
        boot=creation["boot"], claim_sha256=creation["claim_sha256"],
        recorder={"device": creation["recorder_identity"][0],
                  "inode": creation["recorder_identity"][1],
                  "uid": creation["recorder_identity"][2],
                  "mode": creation["recorder_identity"][3]})
    expected["inner"]["boot"] = creation["boot"]
    host.boot = creation["boot"]
    host.supervisor_identity["boot"] = creation["boot"]
    observation = host.guardian_identity.observation
    host.guardian_identity.observation = replace(observation,
        before=replace(observation.before, boot=creation["boot"]),
        after=replace(observation.after, boot=creation["boot"]),
        inner=replace(observation.inner, boot=creation["boot"]))
    host.guardian_observation = host.guardian_identity.observation
    supervisor = late.supervisor
    original, keeper = host.original, host.keeper
    pipes, returned = supervisor.pipes, supervisor._returned_outcome
    host.original = host.keeper = None
    supervisor.used = False
    supervisor.original = supervisor.keeper = None
    supervisor.pipes = None
    supervisor._returned_outcome = None
    late = LateGuardianTransportProjection(host, supervisor, expected=expected,
        attempt=creation["attempt"],
        guardian_executable=PINNED_GUARDIAN_EXECUTABLE)
    host.original, host.keeper = original, keeper
    supervisor.used = True
    supervisor.original, supervisor.keeper = original, keeper
    supervisor.pipes, supervisor._returned_outcome = pipes, returned

    nonce = creation["case_nonce"]
    ready_bytes = (b'{"case_nonce":"' + nonce.encode() + b'"}')
    final_bytes = (b'{"case_nonce":"' + nonce.encode()
                   + b'","qualification_candidate":'
                   + (b'false' if adverse else b'true') + b'}')
    ready_line = (b'D16-HELD-READY ' + nonce.encode() + b' 100 '
                  + hashlib.sha256(ready_bytes).hexdigest().encode() + b'\n')
    final_line = (b'D16-HELD-FINAL ' + nonce.encode() + b' '
                  + hashlib.sha256(final_bytes).hexdigest().encode() + b'\n')
    host.nonce = nonce
    host.ready_bytes, host.final_bytes = ready_bytes, final_bytes
    host.final_decoded = replace(host.final_decoded, raw=final_bytes, nonce=nonce,
                                 boot=creation["boot"])
    host.final_reader.receipts = [
        dict(row, data=(final_bytes if row["name"] == "held-final.json" else row["data"]))
        for row in host.final_reader.receipts]
    old = host.final_snapshot
    snapshot = replace(old, stdout=ready_line + final_line,
        ready_frame=ready_line, final_frame=final_line)
    host.final_snapshot = keeper._keeper.snapshot = snapshot
    return late, host, outcome


def _record_fixture(*, adverse=False):
    """Join exact original producer receipts using synthetic retained bytes."""
    fixture, _guard, initialized, projector = prepared_projection()
    receipt = projector.project(
        fixture.context, initialized, attempt=ATTEMPT,
        packet_sha256=fixture.binding.packet_sha256,
        lane_nonce=fixture.binding.lane_nonce, boot=fixture.binding.boot)
    creation_raw = enrollment_wire.creation_wire.encode(projector, receipt)
    creation = enrollment_wire.creation_wire.decode(creation_raw)

    late, host, outcome = _late_for_creation(creation, adverse=adverse)
    transport_raw = late.project(outcome)
    enrollment = late.enrollment
    record_raw = late_projection_wire.encode(projector, receipt, late, enrollment)
    reopened = _reopened(receipt)
    inner = enrollment.inner
    args = dict(binding=fixture.binding, attempt=ATTEMPT, reopened=reopened,
                inner=inner, guardian_executable=GUARDIAN,
                clock_domain=enrollment.clock_domain, guardian_raw=transport_raw,
                guardian_reference_sha256=hashlib.sha256(transport_raw).hexdigest(),
                guardian_recorder_identity=tuple(creation["recorder_identity"]))
    return (fixture, projector, receipt, late, enrollment, record_raw,
            creation_raw,
            transport_raw, args, host, outcome)


class CreationEnrollmentWireTests(unittest.TestCase):
    def test_encode_moved_without_changing_golden_wire_and_types_are_shared(self):
        _fixture, projector, receipt, late, enrollment, raw, *_rest = _record_fixture()
        self.assertFalse(hasattr(enrollment_wire, "encode"))
        self.assertEqual(late_projection_wire.EnrollmentIdentity,
                         enrollment_wire.EnrollmentIdentity)
        self.assertEqual(late_projection_wire.EnrollmentRecorder,
                         enrollment_wire.EnrollmentRecorder)
        self.assertEqual(late_projection_wire.GuardianEnrollment,
                         enrollment_wire.GuardianEnrollment)
        self.assertEqual(late_projection_wire.encode(projector, receipt, late, enrollment), raw)
        # Pinned output from the pre-move writer (commit 6373caf^).
        self.assertEqual(hashlib.sha256(raw).hexdigest(),
                         "1cdf6fadc48b4870236ae9b8b5b32ea79cec5b8acda501e4f4a3c93404d98747")

    def test_pure_wire_module_has_no_late_projection_or_host_connect_import(self):
        tree = ast.parse(Path(enrollment_wire.__file__).read_text(encoding="utf-8"))
        imported = []
        for node in ast.walk(tree):
            if isinstance(node, ast.Import):
                imported.extend(alias.name for alias in node.names)
            elif isinstance(node, ast.ImportFrom):
                imported.append(node.module or "")
        self.assertFalse(any("guardian_late_projection" in name or "host_connect" in name
                             for name in imported))

    def test_exact_original_receipts_encode_and_independent_comparison(self):
        _fixture, _projector, _receipt, _late, enrollment, raw, creation_raw, transport_raw, args, _host, _outcome = _record_fixture()
        decoded = enrollment_wire.decode(raw)
        self.assertEqual(decoded["schema"], "d16-held-creation-enrollment-v1")
        self.assertEqual(bytes.fromhex(decoded["creation_hex"]), creation_raw)
        result = enrollment_wire.compare(raw, **args)
        self.assertEqual(result.enrollment, enrollment)
        self.assertEqual(result.transport_sha256,
                         hashlib.sha256(transport_raw).hexdigest())
        self.assertEqual(result.expected["guardian"], enrollment.guardian.__dict__)
        with self.assertRaises(FrozenInstanceError):
            result.enrollment.guardian.pid = 999
        changed = result.expected
        changed["guardian"]["pid"] += 1
        self.assertNotEqual(result.expected["guardian"]["pid"],
                            enrollment.guardian.pid + 1)

    def test_adverse_but_settled_late_projection_still_records_identity(self):
        _fixture, _projector, _receipt, late, enrollment, raw, _creation, transport_raw, args, _host, _outcome = _record_fixture(adverse=True)
        self.assertFalse(late.document["eligible"])
        self.assertEqual(late.document["wait"]["raw_status"], 76 << 8)
        self.assertEqual(enrollment.transport_sha256,
                         hashlib.sha256(transport_raw).hexdigest())
        self.assertEqual(enrollment_wire.decode(raw)["enrollment"]["transport_sha256"],
                         enrollment.transport_sha256)
        self.assertEqual(enrollment_wire.compare(raw, **args).enrollment, enrollment)

    def test_producer_refuses_missing_late_projection_and_copied_receipts(self):
        _fixture, projector, receipt, late, enrollment, _raw, _creation, _transport, _args, _host, _outcome = _record_fixture()
        late.enrollment = None
        with self.assertRaises(CustodyError):
            late_projection_wire.encode(projector, receipt, late, enrollment)

        _fixture, projector, receipt, late, enrollment, _raw, _creation, _transport, _args, _host, _outcome = _record_fixture()
        from dataclasses import replace
        with self.assertRaises(CustodyError):
            late_projection_wire.encode(projector, replace(receipt), late, enrollment)
        with self.assertRaises(CustodyError):
            late_projection_wire.encode(projector, receipt, late, replace(enrollment))

    def test_closed_schema_nested_fields_and_cross_record_aliases_refuse(self):
        _fixture, _projector, _receipt, _late, _enrollment, raw, _creation, _transport, args, _host, _outcome = _record_fixture()
        base = enrollment_wire.decode(raw)
        candidates = []
        candidates.append(dict(base, extra="alias"))
        changed = json.loads(raw)
        changed["enrollment"]["unexpected"] = 1
        candidates.append(changed)
        changed = json.loads(raw)
        changed["enrollment"]["attempt"] = "f" * 32
        candidates.append(changed)
        changed = json.loads(raw)
        changed["enrollment"]["recorder"]["inode"] += 1
        candidates.append(changed)
        for candidate in candidates:
            with self.subTest(candidate=candidate.keys()):
                with self.assertRaises(CustodyError):
                    enrollment_wire.decode(_wire(candidate))
        uppercase = dict(base, creation_hex=base["creation_hex"].upper())
        with self.assertRaises(CustodyError):
            enrollment_wire.decode(_wire(uppercase))
        with self.assertRaises(CustodyError):
            enrollment_wire.decode(raw + b" ")
        duplicate = raw.replace(b'"schema":', b'"schema":"extra","schema":', 1)
        with self.assertRaises(CustodyError):
            enrollment_wire.decode(duplicate)

        # A structurally valid foreign creation cannot be paired with this
        # enrollment even if the outer JSON is recanonicalized.
        changed = dict(base)
        creation = enrollment_wire.creation_wire.decode(bytes.fromhex(base["creation_hex"]))
        creation["claim_sha256"] = "f" * 64
        changed["creation_hex"] = enrollment_wire.creation_wire._canonical(creation).hex()
        with self.assertRaises(CustodyError):
            enrollment_wire.decode(_wire(changed))
        with self.assertRaises(CustodyError):
            enrollment_wire.compare(raw, **dict(args, guardian_executable="/private/other"))
        with self.assertRaises(CustodyError):
            enrollment_wire.decode(b"x" * (enrollment_wire.MAX_BYTES + 1))

    def test_independent_inner_actor_recorder_transport_and_reference_are_required(self):
        _fixture, _projector, _receipt, _late, _enrollment, raw, _creation, transport, args, _host, _outcome = _record_fixture()
        mutations = (
            dict(inner=EnrollmentIdentity(**dict(args["inner"].__dict__, pid=args["inner"].pid + 1))),
            dict(guardian_recorder_identity=(1, 999, 503, 0o40700)),
            dict(guardian_recorder_identity=(True, 2, 503, 0o40700)),
            dict(guardian_executable="/private/other"),
            dict(clock_domain="other-clock"),
            dict(guardian_raw=transport + b"x"),
            dict(guardian_reference_sha256="0" * 64),
        )
        for mutation in mutations:
            with self.subTest(mutation=mutation), self.assertRaises(CustodyError):
                enrollment_wire.compare(raw, **dict(args, **mutation))

    def test_compare_hash_pairs_raw_reference_without_decoding_transport_or_effects(self):
        _fixture, _projector, _receipt, _late, _enrollment, raw, _creation, _transport, args, _host, _outcome = _record_fixture()
        with patch.object(transport_codec, "decode", side_effect=AssertionError("must not decode")):
            result = enrollment_wire.compare(raw, **args)
        self.assertIsNotNone(result)


if __name__ == "__main__":
    unittest.main()
