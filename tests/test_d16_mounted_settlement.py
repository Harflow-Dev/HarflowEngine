"""Actual settlement and census logic against isolated scratch files."""
import hashlib
import json
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from d16_runtime import mounted_settlement
from d16_runtime.policy import CustodyError

BOOT = "12345678-1234-1234-1234-123456789abc"


class _Host:
    def __init__(self, run_results=()):
        self.boot = BOOT
        self.events = []
        self.children = []
        self.run_results = list(run_results)
        self.calls = []

    def journal(self, event, **values):
        self.events.append(dict(event=event, **values))

    def run(self, argv, timeout, allowed=(0,), **kwargs):
        self.calls.append((argv, timeout, allowed))
        return self.run_results.pop(0)


class MountedSettlementTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.base = Path(self.temp.name)
        self.binding = {"generation": "a" * 32, "task": "task-1",
                        "attempt": "b" * 32, "operation": "c" * 32}
        self.payload = self.base / "state" / "private-payload"
        (self.payload / self.binding["generation"] / self.binding["task"] /
         self.binding["attempt"]).mkdir(parents=True)

    def _write_evidence(self, *, alter_receipt=False, alter_prefix=False, signal=False):
        receipt = {"measurement": "healthy_output_control", "cleanup": "settled",
                   "fault_armed": False}
        (self.base / "receipt.json").write_text(json.dumps(receipt), encoding="utf-8")
        boot_identity = {"pid": 71, "start_seconds": 10, "start_microseconds": 0,
                         "boot_uuid": BOOT}
        roles = {name: {"identity": dict(boot_identity, pid=pid)}
                 for name, pid in (("owner", 71), ("writer", 72), ("fake", 73))}
        driver = {"guardian_exit": 0, "records": ["D16-GUARDIAN ready",
                   "D16-GUARDIAN final " + json.dumps(receipt, sort_keys=True)]}
        (self.base / "driver.json").write_text(json.dumps(driver), encoding="utf-8")
        (self.base / "guardian.stderr").write_bytes(b"")
        raw = self.payload / self.binding["generation"] / self.binding["task"] / self.binding["attempt"]
        (raw / "stdout.raw").write_bytes(b"healthy output")
        (raw / "stderr.raw").write_bytes(b"")
        (raw / "loss.raw").write_bytes(b"")
        (raw / "stdout.lock").write_bytes(b"")
        (raw / "stderr.lock").write_bytes(b"")
        (raw / "loss.lock").write_bytes(b"")
        prefix_rows = []
        for stage, end in (("baseline", 4), ("gated", len(b"healthy output"))):
            row = {"stage": stage}
            for stream in ("stdout", "stderr"):
                path = raw / (stream + ".raw")
                data = path.read_bytes()
                length = end if stream == "stdout" else 0
                digest = hashlib.sha256(data[:length]).hexdigest()
                row[stream] = {"device": path.stat().st_dev, "inode": path.stat().st_ino,
                               "length": length, "sha256": digest}
            prefix_rows.append(row)
        if alter_prefix:
            prefix_rows[-1]["stdout"]["sha256"] = "0" * 64
        audit = [dict(event="binding", **self.binding),
                 dict(event="registered", roles=roles),
                 dict(event="output-checkpoint", **prefix_rows[0]),
                 {"event": "output-gate"}, {"event": "pipe-write-reply"},
                 dict(event="output-checkpoint", **prefix_rows[1]),
                 {"event": "result-gate"}, {"event": "settled"}]
        if signal:
            audit.append({"event": "signal-intention"})
        (self.base / "custody.jsonl").write_text(
            "".join(json.dumps(row) + "\n" for row in audit), encoding="utf-8")
        if alter_receipt:
            receipt["cleanup"] = "unresolved"
        return {"status": "pass", "guardian_exit": 0, "receipt": receipt}, driver

    def test_actual_evidence_checks_receipt_prefixes_and_copies_bounded_raw_bytes(self):
        result, _ = self._write_evidence()
        host = _Host()
        layout = {"version": 1}
        with mock.patch.object(mounted_settlement, "layout_checkpoint"):
            audit, driver, owner = mounted_settlement.evidence(host, self.base, result, layout)
        self.assertEqual(owner, 71)
        self.assertEqual(len(audit), 8)
        self.assertEqual(driver["guardian_exit"], 0)
        self.assertEqual((self.base / "raw-evidence" / "stdout.raw").read_bytes(),
                         b"healthy output")
        self.assertEqual((self.base / "raw-evidence" / "stderr.raw").read_bytes(), b"")
        self.assertEqual((self.base / "raw-evidence" / "loss.raw").read_bytes(), b"")
        self.assertEqual([row["stream"] for row in host.events], ["stdout", "stderr", "loss"])

    def test_actual_evidence_refuses_receipt_mismatch(self):
        result, _ = self._write_evidence(alter_receipt=True)
        with mock.patch.object(mounted_settlement, "layout_checkpoint"):
            with self.assertRaisesRegex(CustodyError, "guardian actual exit/receipt"):
                mounted_settlement.evidence(_Host(), self.base, result, {"version": 1})

    def test_actual_evidence_refuses_raw_prefix_mismatch(self):
        result, _ = self._write_evidence(alter_prefix=True)
        with mock.patch.object(mounted_settlement, "layout_checkpoint"):
            with self.assertRaisesRegex(CustodyError, "final raw audit prefix differs"):
                mounted_settlement.evidence(_Host(), self.base, result, {"version": 1})

    def test_actual_evidence_refuses_signal_audit(self):
        result, _ = self._write_evidence(signal=True)
        with mock.patch.object(mounted_settlement, "layout_checkpoint"):
            with self.assertRaisesRegex(CustodyError, "incomplete actor audit scope"):
                mounted_settlement.evidence(_Host(), self.base, result, {"version": 1})

    def test_actual_evidence_refuses_registered_process_from_another_boot(self):
        result, _ = self._write_evidence()
        host = _Host()
        host.boot = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa"
        with mock.patch.object(mounted_settlement, "layout_checkpoint"):
            with self.assertRaisesRegex(CustodyError, "registered process boot differs"):
                mounted_settlement.evidence(host, self.base, result, {"version": 1})

    def _assert_nonempty_stream_refused(self, stream):
        result, _ = self._write_evidence()
        raw = self.payload / self.binding["generation"] / self.binding["task"] / self.binding["attempt"]
        (raw / (stream + ".raw")).write_bytes(b"unexpected")
        with mock.patch.object(mounted_settlement, "layout_checkpoint"):
            with self.assertRaisesRegex(CustodyError, "nonempty final stderr/loss"):
                mounted_settlement.evidence(_Host(), self.base, result, {"version": 1})

    def test_actual_evidence_refuses_nonempty_final_stderr(self):
        self._assert_nonempty_stream_refused("stderr")

    def test_actual_evidence_refuses_nonempty_final_loss(self):
        self._assert_nonempty_stream_refused("loss")

    def test_actual_census_checks_same_boot_pids_owner_group_and_two_holder_scopes(self):
        outputs = [
            {"stdout": (BOOT + "\n").encode(), "stderr": b"", "code": 0},
            {"stdout": b"900 1 1\n901 1 1\n", "stderr": b"", "code": 0},
            {"stdout": b"", "stderr": b"", "code": 1},
            {"stdout": b"", "stderr": b"", "code": 1},
        ]
        host = _Host(outputs)
        audit = [{"pid": 71}]
        driver = {"guardian_pid": 72}
        mounted_settlement.census(host, self.base, audit, driver, owner=73)
        self.assertEqual([call[0][:3] for call in host.calls], [
            ["/usr/sbin/sysctl", "-n", "kern.bootsessionuuid"],
            ["/bin/ps", "-axo", "pid=,ppid=,pgid="],
            ["/usr/sbin/lsof", "-t", "+D"],
            ["/usr/sbin/lsof", "-t", "+f"]])
        self.assertEqual(host.calls[-2][2], (1,))
        self.assertEqual(host.calls[-1][2], (1,))

    def test_actual_census_refuses_recorded_pid_owner_group_malformed_rows_and_holders(self):
        cases = [
            (["900 1 1\n901 1 1\n"], [{"pid": 900}], 73, [], "recorded PID"),
            (["900 73 1\n901 1 1\n"], [], 73, [], "owner group"),
            (["not a process row\n"], [], 73, [], "unknown final census"),
            (["900 1 1\n"], [], 73, [(b"17\n", b"", 0)], "holders visible or unknown"),
            (["900 1 1\n"], [], 73, [(b"", b"", 1), (b"17\n", b"", 0)],
             "holders visible or unknown"),
        ]
        for rows, audit, owner, holder, reason in cases:
            with self.subTest(reason=reason):
                prefix = [{"stdout": (BOOT + "\n").encode(), "stderr": b"", "code": 0},
                          {"stdout": "".join(rows).encode(), "stderr": b"", "code": 0}]
                if reason == "holders visible or unknown":
                    prefix.extend({"stdout": stdout, "stderr": stderr, "code": code}
                                  for stdout, stderr, code in holder)
                host = _Host(prefix)
                with self.assertRaisesRegex(CustodyError, reason):
                    mounted_settlement.census(host, self.base, audit, {}, owner)


if __name__ == "__main__":
    unittest.main()
