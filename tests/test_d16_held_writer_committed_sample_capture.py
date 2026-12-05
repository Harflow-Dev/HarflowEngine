"""Canonical codec tests over real schema-9 output-capture observations."""
import hashlib
import json
import tempfile
import unittest
from pathlib import Path

from d16_runtime import held_output_capture_core as output_core
from d16_runtime import held_writer_committed_sample_capture as codec
from d16_runtime.policy import CustodyError, Identity
from d16_output_support import _capture_fixture


BOOT = "12345678-1234-4234-8234-123456789abc"
INIT = (b'{"type":"system","subtype":"init","session_id":'
        b'"e0000000-0000-4000-8000-000000000000","tools":[{"name":"Read"}]}\n')


def sample(directory):
    base, _database, raw_binding, roles, stdout_path, _stderr_path = _capture_fixture(
        directory, stdout=INIT)
    state_path = base / "state"
    marker_path = state_path / "store.identity"
    marker_path.write_text(raw_binding["generation"], encoding="ascii")
    binding = {**raw_binding, "oracle": "scratch-query-only-schema9",
               "shared_memory_rebuild_possible": True}
    checkpoint = output_core.checkpoint(base, binding, roles)
    owner = checkpoint["owner"]
    fake = checkpoint["fake"]

    def role(identity, parent, executable, pgid):
        return {"uid": 503, "pid": identity.pid, "ppid": parent, "pgid": pgid,
                "session": pgid, "executable": executable, "boot": identity.boot_uuid,
                "start_seconds": identity.start_seconds,
                "start_microseconds": identity.start_microseconds}

    owner_exec = "/usr/local/bin/harflow-ctl"
    owner_role = role(owner, 1, owner_exec, owner.pid)
    fake_role = role(fake, owner.pid, "/usr/local/bin/fake-agent", owner.pid)
    writer_identity = Identity(102, 9, 1, BOOT)
    writer_role = role(writer_identity, owner.pid, owner_exec, owner.pid)
    role_pins = {"writer": writer_role, "owner": owner_role, "fake": fake_role}
    stat = stdout_path.stat()
    device = stat.st_dev
    baseline = {
        "database_identity": list(checkpoint["database_identity"]),
        "ownership_phase": checkpoint["ownership_phase"],
        "ownership_revision": checkpoint["ownership_revision"],
        "lifecycle_revision": checkpoint["lifecycle_revision"],
        "stdout_offset": checkpoint["stdout_offset"],
        "stderr_offset": checkpoint["stderr_offset"],
        "stdout": {k: checkpoint["stdout"][k] for k in
                   ("device", "inode", "length", "sha256")},
        "stderr": {k: checkpoint["stderr"][k] for k in
                   ("device", "inode", "length", "sha256")},
    }
    pinned = {"roles": role_pins, "binding": binding, "init_length": len(INIT),
              "baseline": baseline, "base": str(base), "state_root": str(base / "state")}
    observed_ns = int(checkpoint["observed_at"] * 1_000_000_000)
    root = pinned["state_root"]
    generation, task, attempt = (binding[k] for k in ("generation", "task", "attempt"))
    capture = {
        "start_ns": observed_ns - 1_000_000,
        "end_ns": observed_ns + 1_000_000,
        "writer_before": {**writer_role, "zombie": False},
        "writer_after": {**writer_role, "zombie": False},
        "root_before": {"path": root, "device": state_path.stat().st_dev,
                        "inode": state_path.stat().st_ino,
                        "kind": "directory"},
        "root_after": {"path": root, "device": state_path.stat().st_dev,
                       "inode": state_path.stat().st_ino,
                       "kind": "directory"},
        "marker_before": {"path": root + "/store.identity", "device": marker_path.stat().st_dev,
                          "inode": marker_path.stat().st_ino, "kind": "regular"},
        "marker_after": {"path": root + "/store.identity", "device": marker_path.stat().st_dev,
                         "inode": marker_path.stat().st_ino, "kind": "regular"},
        "stdout_descriptor": {"path": root + f"/private-payload/{generation}/{task}/{attempt}/stdout.raw",
                              "device": stat.st_dev, "inode": stat.st_ino,
                              "fd": 5, "access": "u"},
        "checkpoint": checkpoint,
    }
    return pinned, capture


class HeldWriterCommittedSampleCaptureTests(unittest.TestCase):
    def test_round_trip_preserves_bytes_identities_and_canonical_digest(self):
        with tempfile.TemporaryDirectory() as directory:
            pinned, capture = sample(directory)
            raw = codec.encode(capture, pinned=pinned)
            decoded = codec.decode(raw, pinned=pinned)
            self.assertEqual(codec.encode(decoded.capture, pinned=pinned), raw)
            self.assertEqual(decoded.sha256, hashlib.sha256(raw).hexdigest())
            self.assertIs(type(decoded.capture["checkpoint"]["owner"]), Identity)
            self.assertIs(type(decoded.capture["checkpoint"]["fake"]), Identity)
            self.assertEqual(decoded.capture["checkpoint"]["stdout"]["data"], INIT)
            self.assertEqual(decoded.capture["checkpoint"]["stderr"]["data"], b"")

    def test_float_repr_is_canonical_distinct_from_integer_and_digest_is_stable(self):
        with tempfile.TemporaryDirectory() as directory:
            pinned, capture = sample(directory)
            raw_float = codec.encode(capture, pinned=pinned)
            cp = capture["checkpoint"]
            original = cp["observed_at"]
            self.assertIs(type(original), float)
            obj = json.loads(raw_float)
            self.assertEqual(obj["capture"]["checkpoint"]["observed_at"],
                             {"kind": "float", "value": repr(original)})
            self.assertEqual(codec.digest(capture, pinned=pinned),
                             codec.digest(capture, pinned=pinned))
            cp["observed_at"] = int(original)
            capture["start_ns"] = int(original) * 1_000_000_000
            capture["end_ns"] = capture["start_ns"] + 1
            raw_int = codec.encode(capture, pinned=pinned)
            self.assertNotEqual(raw_int, raw_float)
            self.assertNotEqual(hashlib.sha256(raw_int).hexdigest(),
                                hashlib.sha256(raw_float).hexdigest())
            self.assertEqual(codec.decode(raw_int, pinned=pinned).capture["checkpoint"]["observed_at"],
                             int(original))

    def test_raw_writer_descriptor_ready_and_pin_drift_refuse(self):
        mutations = (
            lambda c, p: c["checkpoint"]["stdout"].update(data=INIT + b"x", length=len(INIT)+1,
                sha256=hashlib.sha256(INIT+b"x").hexdigest()),
            lambda c, p: c["writer_after"].update(pid=c["writer_after"]["pid"] + 1),
            lambda c, p: c["stdout_descriptor"].update(fd=True),
            lambda c, p: c["checkpoint"].update(observed_at=c["start_ns"] / 1e9 - 1),
            lambda c, p: p["baseline"]["stdout"].update(inode=p["baseline"]["stdout"]["inode"] + 1),
            lambda c, p: c["checkpoint"].update(binding={**c["checkpoint"]["binding"], "task": "other"}),
        )
        for mutate in mutations:
            with tempfile.TemporaryDirectory() as directory:
                pinned, capture = sample(directory)
                mutate(capture, pinned)
                with self.subTest(mutate=mutate), self.assertRaises(CustodyError):
                    codec.encode(capture, pinned=pinned)

    def test_decoder_rejects_duplicate_and_noncanonical_or_invalid_shapes(self):
        with tempfile.TemporaryDirectory() as directory:
            pinned, capture = sample(directory)
            raw = codec.encode(capture, pinned=pinned)
            duplicate = raw[:-1] + b',"schema":"d16-held-sample-capture-v1"}'
            with self.assertRaisesRegex(CustodyError, "duplicate_key"):
                codec.decode(duplicate, pinned=pinned)
            for broken in (raw + b" ", raw.replace(b'"schema":', b'"unknown":', 1),
                           raw.replace(b'"fd":5', b'"fd":true', 1)):
                with self.subTest(broken=broken[-40:]), self.assertRaises(CustodyError):
                    codec.decode(broken, pinned=pinned)

    def test_decoder_rejects_noncanonical_clock_identity_and_hex_values(self):
        mutations = (
            (lambda value: value["capture"]["checkpoint"]["observed_at"].update(
                value="01.0"), "sample_capture:canonical_float"),
            (lambda value: value["capture"]["checkpoint"]["owner"].update(pid=True),
             "sample_capture:integer"),
            (lambda value: value["capture"]["checkpoint"]["stdout"].update(data="zz"),
             "sample_capture:raw_hex"),
        )
        for mutate, reason in mutations:
            with tempfile.TemporaryDirectory() as directory:
                pinned, capture = sample(directory)
                value = json.loads(codec.encode(capture, pinned=pinned))
                mutate(value)
                raw = json.dumps(value, sort_keys=True, separators=(",", ":"),
                                 ensure_ascii=True).encode("ascii")
                with self.subTest(reason=reason), self.assertRaisesRegex(CustodyError, reason):
                    codec.decode(raw, pinned=pinned)


if __name__ == "__main__":
    unittest.main()
