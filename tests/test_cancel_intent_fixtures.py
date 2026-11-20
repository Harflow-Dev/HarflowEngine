"""Verify the supplemental task-cancel-intent contract specimens."""

import hashlib
import json
from pathlib import Path
import unittest


ROOT = Path(__file__).resolve().parents[1]
DIRECTORY = ROOT / "tests" / "fixtures" / "contracts-v1" / "cancel-intent"
PROVENANCE = ROOT / "tests" / "fixtures" / "provenance" / "contracts-v1-cancel-intent.json"
CAPABILITY = "task-cancel-intent.v1"


def _load(path):
    return json.loads(path.read_bytes())


class CancelIntentFixtureTests(unittest.TestCase):
    def test_provenance_inventory_hashes_and_envelopes_are_exact(self):
        provenance = _load(PROVENANCE)
        self.assertEqual(provenance["canonical_owner"], "HarflowMCP")
        self.assertEqual(provenance["public_version"], "0.0.14")
        self.assertEqual(provenance["capability"], CAPABILITY)
        self.assertEqual(provenance["fixture_directory"], "contracts-v1/cancel-intent")
        self.assertRegex(provenance["source_commit"], r"^[0-9a-f]{40}$")
        self.assertRegex(provenance["source_manifest_sha256"], r"^[0-9a-f]{64}$")
        entries = provenance["files"]
        self.assertEqual(len(entries), 13)
        self.assertEqual({path.name for path in DIRECTORY.iterdir()}, set(entries))

        for name, entry in entries.items():
            raw = (DIRECTORY / name).read_bytes()
            self.assertEqual(hashlib.sha256(raw).hexdigest(), entry["sha256"], name)
            self.assertIn("Authored from contract text", entry["provenance"], name)
            document = json.loads(raw)
            self.assertEqual(document["format"], entry["format"], name)
            self.assertEqual(document["product"], "harflow", name)
            self.assertEqual(document["product_version"], "0.0.14", name)
            self.assertEqual(document["v"], 1, name)
            self.assertEqual(entry["expected_product_version"], "0.0.14", name)
            self.assertEqual(entry["required_capabilities"], [CAPABILITY], name)
            self.assertIs(entry["valid"], name != "invalid-cancel-intent-without-capability.json")

    def test_intent_vocabulary_sequence_timestamp_and_terminal_summary(self):
        names = (
            "ctl-task-cancel-intent-requested.json",
            "ctl-task-cancel-intent-already-requested.json",
            "ctl-task-cancel-intent-recorded-after-settlement.json",
        )
        for name in names:
            document = _load(DIRECTORY / name)
            intent = document["result"]["cancel_intent"]
            self.assertEqual(set(intent), {"accepted_at", "sequence", "state"}, name)
            self.assertEqual(intent["sequence"], 1, name)
            self.assertIn(intent["state"], {"requested", "already_requested", "recorded"}, name)
            self.assertRegex(intent["accepted_at"], r"T.*(?:Z|[+-]\d\d:\d\d)$", name)

        cancelled = _load(DIRECTORY / "ctl-task-status-cancelled-by-intent.json")["task"]
        self.assertEqual(cancelled["status"], "cancelled")
        self.assertEqual(cancelled["exit_code"], -15)
        self.assertTrue(cancelled["output_drained"])
        self.assertEqual(cancelled["summary"], "Completed the requested edits.")
        self.assertEqual(cancelled["cancel_intent"]["state"], "recorded")

        natural = _load(DIRECTORY / "ctl-task-cancel-intent-request-lost-to-natural-exit.json")["result"]
        self.assertEqual(natural["status"], "completed")
        self.assertNotIn("cancel_intent", natural)

    def test_negative_handshake_requires_the_advertised_capability(self):
        provenance = _load(PROVENANCE)
        negative_name = "invalid-cancel-intent-without-capability.json"
        negative = _load(DIRECTORY / negative_name)
        request_name = provenance["files"][negative_name]["reply_fixture"]
        request = _load(DIRECTORY / request_name)
        advertised = set(negative["capabilities"])
        required = set(provenance["files"][request_name]["required_capabilities"])
        self.assertNotIn(CAPABILITY, advertised)
        self.assertIn(CAPABILITY, required)
        self.assertEqual(
            provenance["files"][negative_name]["rejection_reason"],
            "cancel_intent requires task-cancel-intent.v1",
        )
        self.assertEqual(request["result"]["cancel_intent"]["state"], "requested")


if __name__ == "__main__":
    unittest.main()
