"""Fake-only tests for the one-use original creation-facts projection."""

import hashlib
import unittest
from dataclasses import replace
from unittest.mock import patch

from d16_runtime.held_writer_creation_facts import Projector
from d16_runtime.held_writer_owner_handoff import Context, Handoff
from d16_runtime.policy import CustodyError
from tests.test_d16_held_writer_owner_handoff import Harness
from tests.test_d16_held_writer_private_claim import Fixture, binding as private_binding


ATTEMPT = "1" * 32


def prepared_projection():
    with patch("tests.test_d16_held_writer_private_claim.binding",
               lambda: replace(private_binding(), boot="12345678-1234-4234-8234-123456789abc")):
        fixture = Fixture()
    claim = fixture.adapter.claim(fixture.context)
    initialized = fixture.adapter.initialize(fixture.context, claim)
    harness = Harness()
    guard = Handoff(harness.ports, fixture.context)
    guard.used = True
    guard.validated_context = True
    guard.claimed = claim
    guard.initialized = initialized
    projector = Projector(fixture.context, fixture.adapter, guard,
        attempt=ATTEMPT, packet_sha256=fixture.binding.packet_sha256,
        lane_nonce=fixture.binding.lane_nonce, boot=fixture.binding.boot)
    return fixture, guard, initialized, projector


class CreationFactsTests(unittest.TestCase):
    def project(self, fixture, guard, initialized, projector, **changes):
        pins = dict(attempt=ATTEMPT, packet_sha256=fixture.binding.packet_sha256,
                    lane_nonce=fixture.binding.lane_nonce, boot=fixture.binding.boot)
        pins.update(changes)
        return projector.project(fixture.context, initialized, **pins)

    def test_projects_exact_original_objects_and_recomputable_hashes_without_io(self):
        fixture, guard, initialized, projector = prepared_projection()
        event_count = len(fixture.fs.events)
        receipt = self.project(fixture, guard, initialized, projector)

        self.assertIs(receipt.context, fixture.context)
        self.assertIs(receipt.binding, fixture.binding)
        self.assertIs(receipt.claim, fixture.adapter.claim_result)
        self.assertIs(receipt.initialized, initialized)
        self.assertEqual(receipt.attempt, ATTEMPT)
        self.assertEqual(receipt.packet_sha256, fixture.binding.packet_sha256)
        self.assertEqual(receipt.names, ("claim-one", "case-one", "recorder-one"))
        self.assertEqual(len(set(receipt.descriptors)), 4)
        self.assertEqual(receipt.claim_sha256, hashlib.sha256(receipt.claim_bytes).hexdigest())
        self.assertEqual(receipt.spec_sha256, hashlib.sha256(receipt.spec_bytes).hexdigest())
        self.assertEqual(receipt.claim_bytes, fixture.adapter.claim_result.receipt)
        self.assertEqual(receipt.spec_bytes, initialized.binding.spec_bytes)
        self.assertGreaterEqual(len(receipt.claim_observations), 1)
        self.assertTrue(all(row[1] == "claim-one" for row in receipt.claim_observations))
        self.assertEqual(len(fixture.fs.events), event_count)
        with self.assertRaises(CustodyError):
            self.project(fixture, guard, initialized, projector)

    def test_accepts_matching_original_directory_bookends_as_directory_metadata_changes(self):
        fixture, guard, initialized, projector = prepared_projection()
        rows = fixture.adapter.observed_named
        case_rows = [row for row in rows if row["name"] == "case-one"]
        self.assertGreaterEqual(len(case_rows), 2)
        original = case_rows[0]["expected"]
        changed = (*original[:5], original[5] + 7, original[6] + 13, original[7] + 17)
        # Each record is still an exact expected/observed pair for the same
        # directory inode. Directory size and timestamps may change during init.
        for row in case_rows[1:]:
            row["expected"] = changed
            row["observed"] = changed

        receipt = self.project(fixture, guard, initialized, projector)
        self.assertEqual(receipt.case_identity, original[:4])

    def test_rejects_coherent_but_foreign_context_claim_and_initialized_objects(self):
        fixture, guard, initialized, projector = prepared_projection()
        event_count = len(fixture.fs.events)
        with self.assertRaises(CustodyError):
            projector.project(Context(fixture.binding), initialized,
                attempt=ATTEMPT, packet_sha256=fixture.binding.packet_sha256,
                lane_nonce=fixture.binding.lane_nonce, boot=fixture.binding.boot)
        self.assertEqual(len(fixture.fs.events), event_count)

        fixture, guard, initialized, projector = prepared_projection()
        foreign = replace(initialized)
        with self.assertRaises(CustodyError):
            self.project(fixture, guard, foreign, projector)

        fixture, guard, initialized, projector = prepared_projection()
        foreign_claim = replace(fixture.adapter.claim_result)
        fixture.adapter.claim_result = foreign_claim
        with self.assertRaises(CustodyError):
            self.project(fixture, guard, initialized, projector)

    def test_rejects_inconsistent_guard_or_swapped_prepared_identity(self):
        fixture, guard, initialized, projector = prepared_projection()
        guard.validated_context = False
        with self.assertRaises(CustodyError):
            self.project(fixture, guard, initialized, projector)

        fixture, guard, initialized, projector = prepared_projection()
        initialized = replace(initialized, binding=replace(
            initialized.binding, case_identity=initialized.binding.recorder_identity))
        guard.initialized = initialized
        with self.assertRaises(CustodyError):
            self.project(fixture, guard, initialized, projector)

    def test_missing_conflicting_and_malformed_original_named_stat_refuse(self):
        for mutation in ("missing", "conflict", "malformed"):
            with self.subTest(mutation=mutation):
                fixture, guard, initialized, projector = prepared_projection()
                indices = [i for i, row in enumerate(fixture.adapter.observed_named)
                           if row["parent"] == fixture.adapter.parent
                           and row["name"] == "claim-one"]
                self.assertTrue(indices)
                if mutation == "missing":
                    fixture.adapter.observed_named = [
                        row for row in fixture.adapter.observed_named
                        if row["name"] != "claim-one"]
                elif mutation == "conflict":
                    row = fixture.adapter.observed_named[indices[-1]]
                    changed = (*row["expected"][:1], row["expected"][1] + 100,
                               *row["expected"][2:])
                    row["expected"] = changed
                    row["observed"] = changed
                else:
                    fixture.adapter.observed_named[indices[0]]["expected"] = [1, 2]
                event_count = len(fixture.fs.events)
                with self.assertRaises(CustodyError):
                    self.project(fixture, guard, initialized, projector)
                self.assertEqual(len(fixture.fs.events), event_count)
                self.assertIsNotNone(projector.refusal)
                with self.assertRaises(CustodyError):
                    self.project(fixture, guard, initialized, projector)

    def test_wrong_parent_name_or_unmatched_named_comparison_refuses(self):
        for mutation in ("wrong-parent", "wrong-name", "unmatched"):
            with self.subTest(mutation=mutation):
                fixture, guard, initialized, projector = prepared_projection()
                if mutation == "wrong-parent":
                    for row in fixture.adapter.observed_named:
                        if row["name"] == "claim-one":
                            row["parent"] += 1
                elif mutation == "wrong-name":
                    for row in fixture.adapter.observed_named:
                        if row["name"] == "claim-one":
                            row["name"] = "claim-alias"
                else:
                    row = next(row for row in fixture.adapter.observed_named
                               if row["name"] == "claim-one")
                    row["observed"] = (*row["observed"][:1],
                                        row["observed"][1] + 1,
                                        *row["observed"][2:])
                event_count = len(fixture.fs.events)
                with self.assertRaises(CustodyError):
                    self.project(fixture, guard, initialized, projector)
                self.assertEqual(len(fixture.fs.events), event_count)

    def test_wrong_attempt_packet_lane_or_boot_is_one_shot_refusal(self):
        for key, value in (("attempt", "2" * 32), ("attempt", "bad"),
                           ("packet_sha256", "f" * 64), ("lane_nonce", "c" * 32),
                           ("boot", "not-a-uuid")):
            with self.subTest(pin=key, value=value):
                fixture, guard, initialized, projector = prepared_projection()
                event_count = len(fixture.fs.events)
                with self.assertRaises(CustodyError):
                    self.project(fixture, guard, initialized, projector, **{key: value})
                self.assertEqual(len(fixture.fs.events), event_count)
                self.assertIsNotNone(projector.refusal)
                with self.assertRaises(CustodyError):
                    self.project(fixture, guard, initialized, projector)

    def test_rejects_descriptor_alias_and_wrong_descriptor_role(self):
        for mutation in ("alias", "wrong-role"):
            with self.subTest(mutation=mutation):
                fixture, guard, initialized, projector = prepared_projection()
                if mutation == "alias":
                    fixture.adapter.handles[-1] = fixture.adapter.parent
                else:
                    fixture.adapter.claim_fd = fixture.adapter.parent
                with self.assertRaises(CustodyError):
                    self.project(fixture, guard, initialized, projector)


if __name__ == "__main__":
    unittest.main()
