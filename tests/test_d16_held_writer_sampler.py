"""Mock-only checks for the held-writer sampling adapter."""
import hashlib
import json
import unittest
from types import SimpleNamespace

from d16_runtime.held_guardian_host import packed
from d16_runtime.held_writer_sampler import ROLE_RAW_CAP, Sampler, parse_lsof
from d16_runtime.policy import CustodyError
from test_d16_held_writer_checkpoint import (
    BASE, BOOT, INIT, ROOT, fixture as checkpoint_fixture,
)

NONCE = "f" * 32
READY_NS = 10_000_000_000
OWNER_PATH = "/usr/local/bin/harflow-ctl"
FAKE_PATH = "/usr/local/bin/fake-agent"


def lsof_bytes(*, fd=5, access=b"u", path=None, device=b"0x9", inode=b"90"):
    path = path or f"{ROOT}/private-payload/{'a' * 32}/task_1/{'b' * 32}/stdout.raw"
    return (b"p701\0\nf" + str(fd).encode() + b"\0a" + access + b"\0D" + device
            + b"\0i" + inode + b"\0n" + path.encode() + b"\0\n")


class Clock:
    def __init__(self, initial=READY_NS):
        self.value = initial
        self.calls = 0

    def __call__(self):
        self.calls += 1
        self.value += 1_000
        return self.value


class Fixture:
    def __init__(self):
        self.pinned, self.checkpoint = checkpoint_fixture()
        self.clock = Clock()
        self.archive = []
        self.keeper_calls = 0
        self.role_calls = []
        self.metadata_calls = []
        self.layout_calls = 0
        self.mutate_keeper_at = None
        self.fail_archive = None
        self.ready = {
            "schema": "d16-held-ready-v1",
            "case_nonce": NONCE,
            "registered_boot": BOOT,
            "roles": self.pinned["roles"],
            "binding": self.pinned["binding"],
            "init_length": len(INIT),
            "baseline": self.pinned["baseline"],
        }
        self.ready["sealed_registration_sha256"] = hashlib.sha256(
            packed(self.ready["roles"])
        ).hexdigest()
        self.ready_bytes = packed(self.ready)
        self.ready_frame = (f"D16-HELD-READY {NONCE} {READY_NS} "
                            f"{hashlib.sha256(self.ready_bytes).hexdigest()}\n").encode()
        self.observed_roles = {name: dict(role) for name, role in self.ready["roles"].items()}

        def snap():
            self.keeper_calls += 1
            if self.mutate_keeper_at == self.keeper_calls:
                return self.snapshot(clean=False)
            return self.snapshot()

        self.sampler = Sampler(
            nonce=NONCE,
            boot=BOOT,
            base=BASE,
            executables={"owner": OWNER_PATH, "writer": OWNER_PATH, "fake": FAKE_PATH},
            keeper_snapshot=snap,
            read_named=self.read_named,
            layout=self.layout,
            role_probe=self.role_probe,
            checkpoint=self.checkpoint_at_clock,
            metadata=self.metadata,
            now_ns=self.clock,
            recorder=self.record,
        )

    def snapshot(self, *, clean=True):
        return SimpleNamespace(
            clean_ready=clean,
            close_started_ns=None,
            close_reason=None,
            wait_status=None,
            stdout_eof=False,
            stderr_eof=False,
            done=False,
            faults=(),
            final_frame=None,
            ready_frame=self.ready_frame,
            ready_ns=READY_NS,
        )

    def record(self, label, receipt):
        self.archive.append((label, receipt))
        if self.fail_archive == label:
            raise OSError("receipt sink failed")

    def read_named(self, name, cap):
        data = self.ready_bytes if name == "held-ready.json" else INIT
        return {"data": data, "device": 9, "inode": 100 if name.endswith("json") else 90,
                "kind": "regular"}

    def layout(self, path):
        self.layout_calls += 1
        if path == ROOT:
            return {"path": path, "device": 9, "inode": 70, "kind": "directory"}
        return {"path": path, "device": 9, "inode": 71, "kind": "regular"}

    def role_probe(self, name, original_pid, deadline_ns):
        self.role_calls.append((name, original_pid, deadline_ns))
        role = self.observed_roles[name]
        if role["pid"] != original_pid:
            raise CustodyError("role pid changed")
        return {"role": dict(role), "alive": True, "zombie": False,
                "raw": b"independent-role-receipt"}

    def checkpoint_at_clock(self, base, binding, roles):
        observed = self.clock.value / 1_000_000_000
        value = self.checkpoint()["checkpoint"]
        value["observed_at"] = observed
        return value

    def metadata(self, argv, deadline_ns):
        self.metadata_calls.append((argv, deadline_ns))
        return {"stdout": lsof_bytes(), "stderr": b"", "wait_status": 0,
                "stdout_eof": True, "stderr_eof": True}

    def admitted(self):
        self.sampler.admit()
        return self.sampler


class HeldWriterSamplerTests(unittest.TestCase):
    def test_ready_receipt_and_two_samples_form_comparator_pair(self):
        fixture = Fixture()
        sampler = fixture.admitted()
        self.assertEqual(sampler.pinned["roles"], fixture.ready["roles"])

        pre, pre_capture, pre_receipts = sampler.sample(READY_NS + 30_000_000_000)
        post, post_capture, post_receipts = sampler.sample(READY_NS + 60_000_000_000)
        self.assertEqual(pre.init_bytes, INIT)
        self.assertEqual(post.init_bytes, INIT)
        self.assertEqual(set(pre_capture), {
            "start_ns", "end_ns", "writer_before", "writer_after", "root_before",
            "root_after", "marker_before", "marker_after", "stdout_descriptor", "checkpoint",
        })
        self.assertNotIn("owner", pre_capture)
        self.assertEqual(set(pre_receipts["roles_before"]), {"writer", "owner", "fake"})
        self.assertEqual(set(post_receipts["roles_after"]), {"writer", "owner", "fake"})
        self.assertEqual(pre_receipts["keeper_after"].close_started_ns, None)
        pair = __import__("d16_runtime.held_writer_checkpoint", fromlist=["pair"]).pair
        result = pair(READY_NS, pre.end_ns + 1, post.start_ns - 1,
                      post.end_ns + 1, post.end_ns + 2, pre, post)
        self.assertEqual(result.pre.init_bytes, INIT)
        self.assertNotEqual(pre_capture["stdout_descriptor"]["fd"], 1)
        self.assertEqual(len(fixture.metadata_calls), 2)
        # The selector is an absolute path beneath the exact validated case.
        self.assertEqual(fixture.metadata_calls[0][0], (
            "/usr/sbin/lsof", "-a", "-p", "701", "-F0pfaDin", "-nP", "--",
            ROOT + f"/private-payload/{'a' * 32}/task_1/{'b' * 32}/stdout.raw"))
        self.assertTrue(all(pid == fixture.ready["roles"][name]["pid"]
                            for name, pid, _ in fixture.role_calls))
        with self.assertRaises(CustodyError):
            sampler.sample(READY_NS + 60_000_000_000)

    def test_ready_digest_init_and_registered_role_pins_fail_closed(self):
        cases = []
        f = Fixture(); f.ready_bytes = f.ready_bytes + b" "
        cases.append(f)
        f = Fixture(); f.ready["roles"]["writer"]["boot"] = "e0000000-0000-4000-8000-000000000000"
        f.ready["sealed_registration_sha256"] = hashlib.sha256(packed(f.ready["roles"])).hexdigest()
        f.ready_bytes = packed(f.ready)
        f.ready_frame = (f"D16-HELD-READY {NONCE} {READY_NS} {hashlib.sha256(f.ready_bytes).hexdigest()}\n").encode()
        cases.append(f)
        f = Fixture(); f.ready["roles"]["writer"]["executable"] = "/tmp/other-writer"
        f.ready["sealed_registration_sha256"] = hashlib.sha256(packed(f.ready["roles"])).hexdigest()
        f.ready_bytes = packed(f.ready)
        f.ready_frame = (f"D16-HELD-READY {NONCE} {READY_NS} {hashlib.sha256(f.ready_bytes).hexdigest()}\n").encode()
        cases.append(f)
        f = Fixture()
        f.ready_frame = f.ready_frame[:-65] + b"0" * 64 + b"\n"
        cases.append(f)
        f = Fixture(); f.read_named = lambda name, cap: {"data": b"wrong", "device": 9, "inode": 1, "kind": "regular"}
        f.sampler.read_named = f.read_named
        cases.append(f)
        for item in cases:
            with self.subTest(item=item), self.assertRaises(CustodyError):
                item.sampler.admit()
            self.assertTrue(item.sampler._failed)
            with self.assertRaises(CustodyError):
                item.sampler.admit()

    def test_sample_refuses_changed_roles_layout_and_expired_metadata(self):
        mutations = (
            ("pid", lambda row: row.update(pid=row["pid"] + 1)),
            ("birth", lambda row: row.update(start_seconds=row["start_seconds"] + 1)),
            ("boot", lambda row: row.update(boot="e0000000-0000-4000-8000-000000000000")),
            ("path", lambda row: row.update(executable="/tmp/replacement")),
            ("pgid", lambda row: row.update(pgid=row["pgid"] + 1)),
            ("session", lambda row: row.update(session=row["session"] + 1)),
        )
        for label, mutate in mutations:
            f = Fixture(); f.admitted()
            original_probe = f.sampler.role_probe
            def changed(name, pinned, deadline, *, _label=label, _mutate=mutate):
                receipt = original_probe(name, pinned, deadline)
                if name == "writer":
                    _mutate(receipt["role"])
                return receipt
            f.sampler.role_probe = changed
            with self.subTest(label=label), self.assertRaises(CustodyError):
                f.sampler.sample(READY_NS + 30_000_000_000)
            self.assertTrue(f.sampler._failed)

        f = Fixture(); f.admitted()
        original_layout = f.sampler.layout
        calls = 0
        def changed_layout(path):
            nonlocal calls
            calls += 1
            row = original_layout(path)
            if path == ROOT + "/store.identity" and calls == 2:
                row["inode"] += 1
            return row
        f.sampler.layout = changed_layout
        with self.assertRaises(CustodyError):
            f.sampler.sample(READY_NS + 30_000_000_000)

        f = Fixture(); f.admitted(); f.clock.value = READY_NS + 30_000_000_000
        with self.assertRaises(CustodyError):
            f.sampler.sample(READY_NS + 30_000_000_000)
        self.assertEqual(f.metadata_calls, [])

        f = Fixture(); f.admitted(); f.clock.value = READY_NS - 2_000
        with self.assertRaises(CustodyError):
            f.sampler.sample(READY_NS + 30_000_000_000)
        self.assertEqual(f.metadata_calls, [])

        f = Fixture(); f.admitted(); f.sampler._clock()
        f.clock.value = READY_NS - 2_000
        with self.assertRaises(CustodyError):
            f.sampler.sample(READY_NS + 30_000_000_000)
        self.assertEqual(f.metadata_calls, [])

        f = Fixture(); sampler = f.admitted(); f.ready_frame = b"changed guardian frame\n"
        with self.assertRaises(CustodyError):
            sampler.sample(READY_NS + 30_000_000_000)
        self.assertTrue(sampler._failed)

    def test_checkpoint_raw_and_descriptor_mismatches_are_archived_then_refused(self):
        cases = (
            ("checkpoint-raw", "checkpoint"),
            ("descriptor-path", "lsof"),
            ("descriptor-inode", "lsof"),
            ("role-dead", "roles-before-fake"),
            ("role-zombie", "roles-before-fake"),
        )
        for label, expected_receipt in cases:
            f = Fixture(); f.admitted()
            if label == "checkpoint-raw":
                original = f.sampler.checkpoint
                def changed_checkpoint(*args):
                    value = original(*args)
                    value["stdout_offset"] += 1
                    return value
                f.sampler.checkpoint = changed_checkpoint
            elif label == "descriptor-path":
                f.sampler.metadata = lambda _a, _d: {
                    "stdout": lsof_bytes(path=ROOT + "/wrong"), "stderr": b"", "wait_status": 0,
                    "stdout_eof": True, "stderr_eof": True}
            elif label == "descriptor-inode":
                f.sampler.metadata = lambda _a, _d: {
                    "stdout": lsof_bytes(inode=b"91"), "stderr": b"", "wait_status": 0,
                    "stdout_eof": True, "stderr_eof": True}
            elif label == "role-dead":
                f.sampler.role_probe = lambda n, p, d: {
                    "role": dict(f.observed_roles[n]), "alive": False, "zombie": False, "raw": b"role"}
            elif label == "role-zombie":
                f.sampler.role_probe = lambda n, p, d: {
                    "role": dict(f.observed_roles[n]), "alive": True, "zombie": True, "raw": b"role"}
            with self.subTest(label=label), self.assertRaises(CustodyError):
                f.sampler.sample(READY_NS + 30_000_000_000)
            archived = [name for name, _ in f.archive]
            self.assertIn(expected_receipt, archived)
            self.assertTrue(f.sampler._failed)
            with self.assertRaises(CustodyError):
                f.sampler.sample(READY_NS + 30_000_000_000)

    def test_keeper_close_and_archive_failure_preserve_adverse_evidence(self):
        f = Fixture(); f.admitted(); f.mutate_keeper_at = 3
        with self.assertRaises(CustodyError):
            f.sampler.sample(READY_NS + 30_000_000_000)
        self.assertTrue(f.sampler._failed)
        self.assertIn("sample-keeper-after", [label for label, _ in f.archive])

        f = Fixture(); f.admitted(); f.fail_archive = "root-before"
        with self.assertRaises(OSError):
            f.sampler.sample(READY_NS + 30_000_000_000)
        self.assertTrue(f.sampler._failed)
        self.assertNotIn("lsof", [label for label, _ in f.archive])

    def test_lsof_parser_accepts_writable_records_without_fd_assumption(self):
        for fd, access in ((0, b"u"), (17, b"w")):
            result = parse_lsof(lsof_bytes(fd=fd, access=access), 701)
            self.assertEqual(result["fd"], fd)
            self.assertEqual(result["access"], access.decode())
        invalid = (
            lsof_bytes(fd=1, access=b"r"),
            lsof_bytes(path="relative/path"),
            lsof_bytes(device=b"bogus"),
            lsof_bytes(inode=b"999999999999999999999999999999999999999999"),
            lsof_bytes() + b"extra\0\n",
            lsof_bytes().replace(b"au\0", b"au\0au\0"),
            lsof_bytes().replace(b"f5\0", b"f5\0a u\0"),
            b"p701\0\nf5\0au\0D0x9\0i90\0n" + f"{ROOT}/x\0".encode(),
            lsof_bytes().replace(b"p701", b"p702"),
        )
        for raw in invalid:
            with self.subTest(raw=raw), self.assertRaises(CustodyError):
                parse_lsof(raw, 701)

    def test_metadata_wait_and_eof_and_keeper_ready_are_required(self):
        for changes in (
            {"wait_status": 1},
            {"stdout_eof": False},
            {"stderr_eof": False},
            {"stderr": b"warning"},
        ):
            f = Fixture(); f.admitted()
            f.metadata = lambda _argv, _deadline, values=changes: {
                "stdout": lsof_bytes(), "stderr": b"", "wait_status": 0,
                "stdout_eof": True, "stderr_eof": True, **values,
            }
            f.sampler.metadata = f.metadata
            with self.subTest(changes=changes), self.assertRaises(CustodyError):
                f.sampler.sample(READY_NS + 30_000_000_000)

        f = Fixture(); f.admitted(); f.mutate_keeper_at = 2
        with self.assertRaises(CustodyError):
            f.sampler.sample(READY_NS + 30_000_000_000)
        self.assertEqual(f.metadata_calls, [])

    def test_raw_role_receipts_are_bounded_and_archived_before_interpretation(self):
        for raw in (b"", b"x" * (ROLE_RAW_CAP + 1)):
            f = Fixture(); f.admitted()
            f.sampler.role_probe = lambda name, pid, deadline, value=raw: {
                "role": dict(f.observed_roles[name]), "alive": True,
                "zombie": False, "raw": value}
            with self.subTest(length=len(raw)), self.assertRaises(CustodyError):
                f.sampler.sample(READY_NS + 30_000_000_000)
            label = "roles-before-fake"
            archived = next(value for name, value in f.archive if name == label)
            self.assertEqual(archived["raw"], raw)

        f = Fixture(); f.admitted()
        returned = {"role": dict(f.observed_roles["fake"]), "alive": True,
                    "zombie": False, "raw": bytearray(b"before")}
        f.sampler.role_probe = lambda name, pid, deadline: returned
        # Bytes are required, so the detached receipt fails closed after saving its original value.
        with self.assertRaises(CustodyError):
            f.sampler.sample(READY_NS + 30_000_000_000)
        stored = next(value for name, value in f.archive if name == "roles-before-fake")
        returned["raw"][:] = b"after!"
        self.assertEqual(stored["raw"], bytearray(b"before"))

    def test_base_exceptions_latch_admission_and_sample_without_retry(self):
        for exception in (KeyboardInterrupt, SystemExit):
            f = Fixture()
            f.sampler.read_named = lambda _name, _cap, error=exception: (_ for _ in ()).throw(error())
            with self.subTest(stage="admission", exception=exception.__name__), self.assertRaises(exception):
                f.sampler.admit()
            self.assertTrue(f.sampler._failed)
            with self.assertRaises(CustodyError):
                f.sampler.admit()

            f = Fixture(); f.admitted(); calls = []
            def interrupted(name, original_pid, deadline, error=exception):
                calls.append((name, original_pid))
                raise error()
            f.sampler.role_probe = interrupted
            with self.subTest(stage="sample", exception=exception.__name__), self.assertRaises(exception):
                f.sampler.sample(READY_NS + 30_000_000_000)
            self.assertTrue(f.sampler._failed)
            with self.assertRaises(CustodyError):
                f.sampler.sample(READY_NS + 30_000_000_000)
            self.assertEqual(len(calls), 1)


if __name__ == "__main__":
    unittest.main()
