"""Digest and inventory checks for the vendored HarflowMCP conformance harness."""

import hashlib
import json
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

from conformance_run_support import MANIFEST, PROVENANCE, TESTS

HARNESS = TESTS / "conformance"
CONTRACTS_ROOT = TESTS / "conformance-contracts"
CONTRACTS_PREFIX = "14f0c1fe/contracts/v1/"
CONTRACTS = MANIFEST.parent
ROOT = TESTS.parent
HARNESS_SOURCES = frozenset(
    [
        "__init__.py", "oracles.py", "process.py", "runner.py", "watch_oracle.py",
        "e1/__init__.py", "e1/harness.py", "e1/port.py", "e1/seed.py", "e1/world.py",
        "lifecycle/__init__.py", "lifecycle/__main__.py", "lifecycle/cases.py",
        "lifecycle/cases_watch.py", "lifecycle/observer.py", "lifecycle/participant.py",
        "lifecycle/prestate.py", "lifecycle/runner.py", "lifecycle/seams.py",
        "lifecycle/target.py", "claude_fake/__init__.py", "claude_fake/fake_claude.py",
    ]
)
CONTRACT_EXTRAS = frozenset(["manifest.json", "manifest.sha256"])
PINNED_COMMIT = "14f0c1fe7e9f4734eb7b9a299b65666e0d4f72b8"
HARNESS_COMMIT = "3ce4b9d9f69b3ce6ac6320af549868942eb302ac"


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def actual_files(base):
    return {
        path.relative_to(base).as_posix(): path
        for path in Path(base).rglob("*")
        if path.is_file() and "__pycache__" not in path.parts
    }


def check_tree(entries, base, label):
    """Return a list of problems comparing provenance entries with the files under base."""
    problems = []
    names = [entry["file"] for entry in entries]
    if len(set(names)) != len(names):
        problems.append(f"{label}: duplicate provenance entries")
    for name in names:
        parts = Path(name).parts
        if Path(name).is_absolute() or ".." in parts or not parts:
            problems.append(f"{label}: unsafe path {name}")
    found = actual_files(base)
    for entry in entries:
        path = found.get(entry["file"])
        if path is None:
            problems.append(f"{label}: missing {entry['file']}")
            continue
        data = path.read_bytes()
        if len(data) != entry["bytes"] or sha256(data) != entry["sha256"]:
            problems.append(f"{label}: digest mismatch {entry['file']}")
    for name in sorted(set(found) - set(names)):
        problems.append(f"{label}: unlisted file {name}")
    return problems


def expected_harness_names(base):
    sums = (Path(base) / "claude_fake" / "recordings" / "SHA256SUMS").read_text(encoding="utf-8")
    recordings = {
        "claude_fake/recordings/" + line.partition("  ")[2]
        for line in sums.splitlines() if line
    }
    return HARNESS_SOURCES | recordings | {"claude_fake/recordings/SHA256SUMS"}


def expected_contract_names(base):
    manifest = json.loads((Path(base) / "manifest.json").read_text(encoding="utf-8"))
    return set(manifest["files"]) | CONTRACT_EXTRAS


def check_closure(provenance, harness, contracts_root):
    """Check both trees; the whole contracts root is inventoried, so strays outside v1 fail."""
    contracts = Path(contracts_root) / CONTRACTS_PREFIX
    problems = check_tree(provenance["harness"]["files"], harness, "harness")
    prefixed = [
        {**entry, "file": CONTRACTS_PREFIX + entry["file"]} for entry in provenance["contracts"]["files"]
    ]
    problems += check_tree(prefixed, contracts_root, "contracts")
    listed = {entry["file"] for entry in provenance["harness"]["files"]}
    if listed != expected_harness_names(harness):
        problems.append("harness: file list differs from the required closure")
    listed = {entry["file"] for entry in provenance["contracts"]["files"]}
    if listed != expected_contract_names(contracts):
        problems.append("contracts: file list differs from the manifest entries")
    return problems


def load_provenance():
    return json.loads(PROVENANCE.read_text(encoding="utf-8"))


class VendoredConformanceTests(unittest.TestCase):
    def test_inventory_and_digests(self):
        self.assertEqual(check_closure(load_provenance(), HARNESS, CONTRACTS_ROOT), [])

    def test_identity_fields(self):
        provenance = load_provenance()
        self.assertEqual(provenance["repository"], "Harflow-Dev/HarflowMCP")
        self.assertEqual(provenance["product_version"], "0.0.13")
        self.assertEqual(provenance["harness"]["commit"], HARNESS_COMMIT)
        self.assertEqual(provenance["contracts"]["commit"], PINNED_COMMIT)

    def test_manifest_digest_matches_harness_pin(self):
        provenance = load_provenance()
        digest = sha256(MANIFEST.read_bytes())
        self.assertEqual(provenance["contracts"]["manifest_sha256"], digest)
        source = (HARNESS / "oracles.py").read_text(encoding="utf-8")
        self.assertIn(f"PINNED_MANIFEST_SHA256 = '{digest}'", source)
        recorded = (CONTRACTS / "manifest.sha256").read_text(encoding="utf-8").split()[0]
        self.assertEqual(recorded, digest)

    def test_recordings_digest_matches_harness_pin(self):
        digest = sha256((HARNESS / "claude_fake" / "recordings" / "SHA256SUMS").read_bytes())
        source = (HARNESS / "lifecycle" / "seams.py").read_text(encoding="utf-8")
        self.assertIn(f"EXPECTED_SHA256SUMS = '{digest}'", source)

    def test_no_tracked_bytecode(self):
        if not (ROOT / ".git").exists():
            self.skipTest("not a git checkout")
        tracked = subprocess.run(
            ["git", "ls-files", "tests/conformance", "tests/conformance-contracts"],
            cwd=ROOT, capture_output=True, text=True, check=True,
        ).stdout.splitlines()
        self.assertEqual([name for name in tracked if "__pycache__" in name], [])


class InventoryNegativeTests(unittest.TestCase):
    def setUp(self):
        self.directory = Path(tempfile.mkdtemp(prefix="hfp30t."))
        self.addCleanup(shutil.rmtree, self.directory, True)
        self.harness = self.directory / "conformance"
        self.contracts_root = self.directory / "conformance-contracts"
        self.contracts = self.contracts_root / CONTRACTS_PREFIX
        shutil.copytree(HARNESS, self.harness, ignore=shutil.ignore_patterns("__pycache__"))
        shutil.copytree(CONTRACTS_ROOT, self.contracts_root)
        self.provenance = load_provenance()

    def problems(self):
        return check_closure(self.provenance, self.harness, self.contracts_root)

    def test_copy_is_clean(self):
        self.assertEqual(self.problems(), [])

    def test_missing_file(self):
        (self.harness / "lifecycle" / "cases.py").unlink()
        self.assertTrue(any("missing lifecycle/cases.py" in item for item in self.problems()))

    def test_extra_file(self):
        (self.contracts / "extra.json").write_text("{}", encoding="utf-8")
        self.assertTrue(any("unlisted file 14f0c1fe/contracts/v1/extra.json" in item for item in self.problems()))

    def test_modified_file(self):
        path = self.harness / "oracles.py"
        path.write_bytes(path.read_bytes() + b"\n")
        self.assertTrue(any("digest mismatch oracles.py" in item for item in self.problems()))

    def test_normalized_line_endings_are_detected(self):
        path = self.contracts / "manifest.json"
        path.write_bytes(path.read_bytes().replace(b"\n", b"\r\n"))
        self.assertTrue(any("digest mismatch 14f0c1fe/contracts/v1/manifest.json" in item for item in self.problems()))

    def test_stray_file_outside_pinned_directory(self):
        (self.contracts_root / "stray.txt").write_text("x", encoding="utf-8")
        self.assertTrue(any("unlisted file stray.txt" in item for item in self.problems()))

    def test_unlisted_and_unsafe_provenance_entries(self):
        self.provenance["harness"]["files"].append(
            {"file": "../outside.py", "bytes": 0, "sha256": sha256(b"")}
        )
        self.provenance["harness"]["files"].append(self.provenance["harness"]["files"][0])
        problems = self.problems()
        self.assertTrue(any("unsafe path" in item for item in problems))
        self.assertTrue(any("duplicate" in item for item in problems))

    def test_pycache_is_ignored(self):
        cache = self.harness / "__pycache__"
        cache.mkdir()
        (cache / "x.pyc").write_bytes(b"x")
        self.assertEqual(self.problems(), [])


if __name__ == "__main__":
    unittest.main()
