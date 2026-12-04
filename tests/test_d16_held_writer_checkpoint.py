"""Synthetic checks for independent held-writer checkpoint projections."""
import hashlib
import json
import unittest

from d16_runtime.held_writer_checkpoint import CustodyError, observe, pair
from d16_runtime.policy import Identity


BASE = "/scratch/case"
ROOT = BASE + "/state"
GENERATION = "a" * 32
ATTEMPT = "b" * 32
TASK = "task_1"
OPERATION = "c" * 32
BOOT = "d0000000-0000-4000-8000-000000000000"
INIT = json.dumps({
    "type": "system", "subtype": "init",
    "session_id": "e0000000-0000-4000-8000-000000000000",
    "tools": [{"name": "Read"}],
}, separators=(",", ":")).encode() + b"\n"
EMPTY_HASH = hashlib.sha256(b"").hexdigest()


def role(pid, parent, executable):
    return {"uid": 503, "pid": pid, "ppid": parent, "pgid": 702,
            "session": 702, "executable": executable, "boot": BOOT,
            "start_seconds": 100 + pid, "start_microseconds": 5}


def fixture():
    owner_role = role(702, 1, "/usr/local/bin/harflow-ctl")
    roles = {"writer": role(701, 702, owner_role["executable"]),
             "owner": owner_role,
             "fake": role(703, 702, "/usr/local/bin/fake-agent")}
    owner_id = Identity(702, owner_role["start_seconds"], 5, BOOT)
    fake_id = Identity(703, roles["fake"]["start_seconds"], 5, BOOT)
    binding = {"generation": GENERATION, "task": TASK,
               "attempt": ATTEMPT, "operation": OPERATION,
               "oracle": "scratch-query-only-schema9",
               "shared_memory_rebuild_possible": True}
    common_raw = {"device": 9, "inode": 90, "length": len(INIT),
                  "sha256": hashlib.sha256(INIT).hexdigest()}
    baseline = {
        "database_identity": [9, 80], "ownership_phase": 2,
        "ownership_revision": 7, "lifecycle_revision": 11,
        "stdout_offset": len(INIT), "stderr_offset": 0,
        "stdout": common_raw,
        "stderr": {"device": 9, "inode": 91, "length": 0, "sha256": EMPTY_HASH},
    }
    pinned = {"roles": roles, "binding": binding, "init_length": len(INIT),
              "baseline": baseline, "base": BASE, "state_root": ROOT}

    def checkpoint(revision=11, observed_at=10.0000005):
        return {"binding": dict(binding), "owner": owner_id, "fake": fake_id,
                "database_identity": (9, 80), "ownership_phase": 2,
                "ownership_revision": 7, "lifecycle_revision": revision,
                "stdout_offset": len(INIT), "stderr_offset": 0,
                "stdout": {**common_raw, "data": INIT},
                "stderr": {"device": 9, "inode": 91, "length": 0,
                           "sha256": EMPTY_HASH, "data": b""},
                "observed_at": observed_at}

    def capture(start=10_000_000_000, end=10_000_001_000, revision=11):
        writer_before = dict(roles["writer"], zombie=False)
        writer_after = dict(roles["writer"], zombie=False)
        layout = {"path": ROOT, "device": 9, "inode": 70, "kind": "directory"}
        marker = {"path": ROOT + "/store.identity", "device": 9,
                  "inode": 71, "kind": "regular"}
        return {"start_ns": start, "end_ns": end,
                "writer_before": writer_before, "writer_after": writer_after,
                "root_before": dict(layout), "root_after": dict(layout),
                "marker_before": dict(marker), "marker_after": dict(marker),
                "stdout_descriptor": {
                    "path": ROOT + f"/private-payload/{GENERATION}/{TASK}/{ATTEMPT}/stdout.raw",
                    "device": 9, "inode": 90, "fd": 5, "access": "u"},
                "checkpoint": checkpoint(revision, observed_at=(start + end) / 2 / 1e9)}

    return pinned, capture


class HeldWriterCheckpointTests(unittest.TestCase):
    def test_valid_independent_captures_allow_lifecycle_revision_to_advance(self):
        pinned, capture = fixture()
        pre = observe(pinned, capture(10_000_000_000, 10_000_001_000, 11))
        post = observe(pinned, capture(20_000_000_000, 20_000_001_000, 12))
        evidence = pair(10_000_000_000, 11_000_000_000, 15_000_000_000,
                        21_000_000_000, 22_000_000_000, pre, post)
        self.assertEqual(evidence.pre.stable, evidence.post.stable)
        self.assertEqual(evidence.pre.init_bytes, INIT)
        self.assertEqual(evidence.post.lifecycle_revision, 12)

    def test_role_marker_raw_path_and_fd_mismatches_refuse(self):
        cases = []
        pinned, capture = fixture(); value = capture(); value["writer_after"]["boot"] = "f0000000-0000-4000-8000-000000000000"; cases.append((pinned, value))
        pinned, capture = fixture(); value = capture(); value["writer_before"]["pid"] += 1; cases.append((pinned, value))
        pinned, capture = fixture(); value = capture(); value["marker_after"]["inode"] += 1; cases.append((pinned, value))
        pinned, capture = fixture(); value = capture(); value["root_before"]["kind"] = "regular"; cases.append((pinned, value))
        pinned, capture = fixture(); value = capture(); value["stdout_descriptor"]["path"] += ".other"; cases.append((pinned, value))
        pinned, capture = fixture(); value = capture(); value["stdout_descriptor"]["fd"] = True; cases.append((pinned, value))
        pinned, capture = fixture(); value = capture(); value["stdout_descriptor"]["access"] = "r"; cases.append((pinned, value))
        pinned, capture = fixture(); value = capture(); del value["stdout_descriptor"]; cases.append((pinned, value))
        pinned, capture = fixture(); value = capture(); value["stdout_descriptor"]["device"] = 10; cases.append((pinned, value))
        pinned, capture = fixture(); value = capture(); value["checkpoint"]["stdout"]["inode"] += 1; cases.append((pinned, value))
        pinned, capture = fixture(); value = capture(); value["start_ns"] = True; cases.append((pinned, value))
        for pinned, value in cases:
            with self.subTest(value=value), self.assertRaises(CustodyError):
                observe(pinned, value)

    def test_frame_hash_offset_ownership_and_observation_bounds_refuse(self):
        mutations = (
            lambda c: c["checkpoint"]["stdout"].update(data=INIT + b"x"),
            lambda c: c["checkpoint"]["stdout"].update(sha256="0" * 64),
            lambda c: c["checkpoint"].update(stdout_offset=len(INIT) + 1),
            lambda c: c["checkpoint"].update(ownership_revision=8),
            lambda c: c["checkpoint"].update(binding={**c["checkpoint"]["binding"], "task": "other"}),
            lambda c: c["checkpoint"].update(lifecycle_revision=10),
            lambda c: c["checkpoint"].update(owner=Identity(702, 999, 5, BOOT)),
            lambda c: c["checkpoint"].update(observed_at=1.0),
        )
        for mutate in mutations:
            pinned, capture = fixture(); value = capture(); mutate(value)
            with self.subTest(mutate=mutate), self.assertRaises(CustodyError):
                observe(pinned, value)

    def test_extra_or_invalid_init_frames_refuse(self):
        for data in (INIT + INIT, INIT.rstrip(b"\n"), b"not-json\n"):
            pinned, capture = fixture(); value = capture()
            raw = value["checkpoint"]["stdout"]
            raw.update(data=data, length=len(data), sha256=hashlib.sha256(data).hexdigest())
            pinned["init_length"] = len(data)
            pinned["baseline"]["stdout"].update(length=len(data), sha256=raw["sha256"])
            pinned["baseline"]["stdout_offset"] = len(data)
            value["checkpoint"]["stdout_offset"] = len(data)
            value["checkpoint"]["observed_at"] = (value["start_ns"] + value["end_ns"]) / 2 / 1e9
            value["stdout_descriptor"]["inode"] = raw["inode"]
            with self.subTest(data=data), self.assertRaises(CustodyError):
                observe(pinned, value)

    def test_pair_timing_accepts_inclusive_deadlines_and_rejects_plus_one(self):
        pinned, capture = fixture()
        ready = 10_000_000_000
        pre = observe(pinned, capture(ready, ready + 1_000))
        post = observe(pinned, capture(ready + 40_000_000_000, ready + 40_000_001_000))
        # Inclusive +30s collector start, +60s second sample end, +70s close.
        post = type(post)(ready + 59_999_999_000, ready + 60_000_000_000,
                          post.lifecycle_revision, post.stable, post.init_bytes)
        accepted = pair(ready, ready + 30_000_000_000, ready + 50_000_000_000,
                        ready + 69_999_999_999, ready + 70_000_000_000, pre, post)
        self.assertEqual(accepted.timestamps[1], ready + 30_000_000_000)
        over_60 = type(post)(ready + 60_000_000_000, ready + 60_000_000_001,
                             post.lifecycle_revision, post.stable, post.init_bytes)
        for args in (
            (ready, ready + 30_000_000_001, ready + 50_000_000_000,
             ready + 69_999_999_999, ready + 70_000_000_000),
            (ready, ready + 20_000_000_000, ready + 60_000_000_001,
             ready + 69_999_999_999, ready + 70_000_000_000),
            (ready, ready + 20_000_000_000, ready + 50_000_000_000,
             ready + 70_000_000_000, ready + 70_000_000_001),
        ):
            with self.subTest(args=args), self.assertRaises(CustodyError):
                pair(*args, pre, post)
        with self.assertRaises(CustodyError):
            pair(ready, ready + 20_000_000_000, ready + 50_000_000_000,
                 ready + 69_999_999_999, ready + 70_000_000_000, pre, over_60)

    def test_pair_rejects_boolean_timestamps_and_changed_stable_fields(self):
        pinned, capture = fixture()
        pre = observe(pinned, capture(10_000_000_000, 10_000_001_000))
        post = observe(pinned, capture(20_000_000_000, 20_000_001_000, 12))
        with self.assertRaises(CustodyError):
            pair(True, 11_000_000_000, 15_000_000_000, 21_000_000_000,
                 22_000_000_000, pre, post)
        changed = type(post)(post.start_ns, post.end_ns, post.lifecycle_revision,
                             post.stable + ("changed",), post.init_bytes)
        with self.assertRaises(CustodyError):
            pair(10_000_000_000, 11_000_000_000, 15_000_000_000,
                 21_000_000_000, 22_000_000_000, pre, changed)


if __name__ == "__main__":
    unittest.main()
