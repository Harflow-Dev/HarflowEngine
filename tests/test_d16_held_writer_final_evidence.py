"""Synthetic producer-format tests for authenticated final evidence projection."""

import hashlib
import json
import unittest

from d16_runtime.held_guardian_host import packed
from d16_runtime.held_guardian_host_io import BOOT, ENV, NUMERIC
from d16_runtime.held_guardian_system_receipts import encode
from d16_runtime.held_writer_final_evidence import decode_final_evidence
from d16_runtime.policy import CustodyError
from d16_runtime.release_observer_evidence import decode_observation


NONCE = "0123456789abcdef0123456789abcdef"
BOOT_ID = "12345678-1234-4234-8234-123456789abc"
BASE = "/private/tmp/d16-final-evidence"
OBSERVER_SHA = "a" * 64
UID = 503


def boot_probe(start, end=None):
    return dict(start_ns=start, end_ns=start + 1 if end is None else end, argv=list(BOOT),
                stdout=(BOOT_ID + "\n").encode(), stderr=b"", exit_status=0,
                stdout_eof=True, stderr_eof=True)


def role_records():
    owner = dict(uid=UID, pid=301, ppid=1, pgid=301, session=301,
        executable="/private/tmp/ctl", boot=BOOT_ID, start_seconds=100,
        start_microseconds=1)
    writer = dict(uid=UID, pid=302, ppid=301, pgid=301, session=301,
        executable="/private/tmp/ctl", boot=BOOT_ID, start_seconds=101,
        start_microseconds=2)
    fake = dict(uid=UID, pid=303, ppid=301, pgid=301, session=301,
        executable="/private/tmp/fake", boot=BOOT_ID, start_seconds=102,
        start_microseconds=3)
    return dict(fake=fake, writer=writer, owner=owner)


def owned(pid, argv, start, end, *, kind="metadata", status=0, stdout=b"",
          stderr=b"", failed=False, stdout_eof=True, stderr_eof=True):
    return dict(pid=pid, argv=list(argv), kind=kind, stdout=stdout, stderr=stderr,
        wait_result=status, start_ns=start, end_ns=end, failed=failed,
        stdin_closed=True, stdin_close_attempted=True, configured=True,
        record_attempted=True, original=pid + 10000,
        environment=dict(ENV), cwd=BASE,
        original_handles=dict(stdin=pid + 1, stdout=pid + 2, stderr=pid + 3),
        stdout_eof=stdout_eof, stderr_eof=stderr_eof,
        stdout_close_attempted=True, stderr_close_attempted=True,
        stdout_closed=True, stderr_closed=True,
        stdout_close_error=None, stderr_close_error=None)


def observation(role, identity, start, end):
    registration_digest = hashlib.sha256(packed(role_records())).hexdigest()
    before = boot_probe(start)
    after = boot_probe(end - 1)
    # The producer's observation exchange is strictly between boot bookends.
    before["end_ns"] = start + 1
    exchange_start, exchange_end = start + 2, start + 3
    after["start_ns"] = start + 4
    after["end_ns"] = end
    bracket = dict(case_id=NONCE, observer_sha256=OBSERVER_SHA,
        sealed_registration_sha256=registration_digest, before=before,
        exchange=dict(start_ns=exchange_start, end_ns=exchange_end,
            request=f"observe {role}\n".encode(), reply=b"D16/1 observation Dead\n"),
        after=after)
    pin = dict(case_id=NONCE, observer_sha256=OBSERVER_SHA,
        sealed_registration_sha256=registration_digest, role=role,
        identity={k: v for k, v in identity.items() if k != "uid"})
    return dict(bracket=bracket, decoded=decode_observation(pin, bracket))


class Fixture:
    def __init__(self, *, candidate=True, observer_stdout=b"", observer_stderr=b"",
                 observer_wait=0, observer_errors=(), observer_fault=False):
        self.roles = role_records()
        self.ready = dict(schema="d16-held-ready-v1", case_nonce=NONCE,
            registered_boot=BOOT_ID,
            sealed_registration_sha256=hashlib.sha256(packed(self.roles)).hexdigest(),
            roles=self.roles, binding={}, init_length=0, baseline={})
        self.ready_bytes = packed(self.ready)
        self.observer = dict(stdout=observer_stdout, stderr=observer_stderr,
            exchanges=(), canonical_frames=(), stdout_eof=True, stderr_eof=True,
            wait_result=observer_wait, stdin_closed=True, close_attempted=True,
            early_exit_result=None, errors=tuple(observer_errors), pending_helpers=(),
            capture_complete=True)
        # The observer's enrolled original is represented by this original entry;
        # its separate wait and EOF facts live in the producer's observer record.
        originals = [owned(700, ["observer"], 2, 3, kind="observer")]
        originals.extend([
            owned(701, BOOT, 50, 52, stdout=(BOOT_ID + "\n").encode()),
            owned(702, NUMERIC, 53, 55, stdout=b"1 0 1 0\n"),
            owned(703, ["/usr/sbin/lsof", "-t", "+D", BASE + "/state"],
                  56, 58, status=1),
            owned(704, BOOT, 59, 61, stdout=(BOOT_ID + "\n").encode()),
        ])
        rows = {1: (0, 1, 0)}
        sessions = {1: 1}
        vanished = []
        evidence = dict(rows=rows, sessions=sessions, vanished=vanished,
            before=boot_probe(50, 52), after=boot_probe(59, 61))
        roles_observations = [
            observation(name, self.roles[name], 10 + i * 8, 15 + i * 8)
            for i, name in enumerate(("fake", "writer", "owner"))
        ]
        self.retained = dict(schema="d16-held-host-retained-v1",
            originals=originals, observer=self.observer, observer_fault=observer_fault,
            observer_recorded=(len(observer_stdout), len(observer_stderr), 0),
            raw_boot=(), observations=roles_observations, rejected_observations=(),
            session_evidence=[dict(rows=rows, sessions=sessions, vanished=vanished,
                                   error=None)], ready=self.ready_bytes, init=b"",
            roles=self.roles, historical=(301, 302, 303),
            census=dict(final_evidence=evidence),
            registry=dict(counts={}, phase="final", retained=0),
            socket_close_attempted=())
        self.retained_bytes = encode(self.retained)
        self.final = dict(schema="d16-held-final-v1", case_nonce=NONCE,
            registered_boot=BOOT_ID,
            reasons=[] if candidate else ["healthy eligibility failed"],
            qualification_candidate=candidate, guardian_return_allowed=True,
            retained_evidence_sha256=hashlib.sha256(self.retained_bytes).hexdigest(),
            incremental_journal_complete=True)
        self.final_bytes = encode(self.final)
        self.final_frame = (b"D16-HELD-FINAL " + NONCE.encode() + b" "
            + hashlib.sha256(self.final_bytes).hexdigest().encode() + b"\n")

    def args(self):
        return dict(base=BASE, nonce=NONCE, boot=BOOT_ID,
            observer_sha256=OBSERVER_SHA, final_frame=self.final_frame,
            final_bytes=self.final_bytes, retained_bytes=self.retained_bytes,
            ready_bytes=self.ready_bytes)

    def refresh(self):
        self.retained_bytes = encode(self.retained)
        self.final["retained_evidence_sha256"] = hashlib.sha256(self.retained_bytes).hexdigest()
        self.final_bytes = encode(self.final)
        self.final_frame = (b"D16-HELD-FINAL " + NONCE.encode() + b" "
            + hashlib.sha256(self.final_bytes).hexdigest().encode() + b"\n")

    def replace_retained_bytes(self, raw):
        self.retained_bytes = raw
        self.final["retained_evidence_sha256"] = hashlib.sha256(raw).hexdigest()
        self.final_bytes = encode(self.final)
        self.final_frame = (b"D16-HELD-FINAL " + NONCE.encode() + b" "
            + hashlib.sha256(self.final_bytes).hexdigest().encode() + b"\n")


class FinalEvidenceTests(unittest.TestCase):
    def test_healthy_producer_bytes_project_qualified_receipt(self):
        fixture = Fixture()
        result = decode_final_evidence(**fixture.args())
        self.assertEqual(result.raw, fixture.final_bytes)
        self.assertEqual(result.nonce, NONCE)
        self.assertEqual(result.boot, BOOT_ID)
        self.assertTrue(result.guardian_return_allowed)
        self.assertTrue(result.qualification_candidate)
        self.assertTrue(result.disposition_complete)

    def test_complete_adverse_guardian_evidence_does_not_require_healthy_observer(self):
        fixture = Fixture(candidate=False, observer_stderr=b"diagnostic\n",
                          observer_wait=1, observer_errors=("observer warning",),
                          observer_fault=True)
        fixture.observer["stderr"] = b"diagnostic\n"
        fixture.observer["wait_result"] = 1
        fixture.observer["errors"] = ("observer warning",)
        fixture.refresh()
        result = decode_final_evidence(**fixture.args())
        self.assertTrue(result.guardian_return_allowed)
        self.assertFalse(result.qualification_candidate)
        self.assertTrue(result.disposition_complete)

    def test_frame_digest_ready_and_observer_pins_are_bound(self):
        mutations = (
            lambda a: a.__setitem__("final_frame", b"bad\n"),
            lambda a: a.__setitem__("observer_sha256", "c" * 64),
            lambda a: a.__setitem__("ready_bytes", b"{}"),
        )
        for mutate in mutations:
            with self.subTest(mutate=mutate):
                fixture = Fixture()
                args = fixture.args()
                mutate(args)
                with self.assertRaises(CustodyError):
                    decode_final_evidence(**args)

    def test_missing_observer_custody_raw_refusal_and_truncated_stream_refuse(self):
        for stdout in (b"D16/1 refused pending-helper 901\n",
                       b"diagnostic without final newline", b"frame\nD16/1 refused pending-helper 901\n"):
            with self.subTest(stdout=stdout):
                fixture = Fixture(observer_stdout=stdout)
                fixture.observer["stdout"] = stdout
                fixture.observer_recorded = (len(stdout), 0, 0)
                fixture.retained["observer_recorded"] = (len(stdout), 0, 0)
                fixture.refresh()
                with self.assertRaises(CustodyError):
                    decode_final_evidence(**fixture.args())

        fixture = Fixture()
        fixture.retained["observer"]["capture_complete"] = False
        fixture.refresh()
        with self.assertRaises(CustodyError):
            decode_final_evidence(**fixture.args())

    def test_census_holder_order_and_original_settlement_are_required(self):
        mutations = (
            lambda f: f.retained["census"]["final_evidence"]["after"].update(exit_status=1),
            lambda f: f.retained["originals"][-2].update(argv=["/usr/bin/lsof"]),
            lambda f: f.retained["originals"][-2].update(wait_result=0),
            lambda f: f.retained["originals"][-1].update(stdout_eof=False),
            lambda f: f.retained["session_evidence"][-1].update(error="unavailable"),
            lambda f: f.retained["census"]["final_evidence"].update(rows={}),
            lambda f: f.retained["originals"].__setitem__(slice(-4, None),
                list(reversed(f.retained["originals"][-4:]))),
            lambda f: f.retained["originals"][-2].update(stderr=b"warning"),
        )
        for mutate in mutations:
            with self.subTest(mutate=mutate):
                fixture = Fixture()
                mutate(fixture)
                fixture.refresh()
                with self.assertRaises(CustodyError):
                    decode_final_evidence(**fixture.args())

    def test_final_digest_journal_and_duplicate_key_fail_closed(self):
        fixture = Fixture()
        args = fixture.args()
        args["retained_bytes"] += b" "
        with self.assertRaises(CustodyError):
            decode_final_evidence(**args)

        fixture = Fixture()
        fixture.final["incremental_journal_complete"] = False
        fixture.final_bytes = encode(fixture.final)
        fixture.final_frame = (b"D16-HELD-FINAL " + NONCE.encode() + b" "
            + hashlib.sha256(fixture.final_bytes).hexdigest().encode() + b"\n")
        with self.assertRaises(CustodyError):
            decode_final_evidence(**fixture.args())

        fixture = Fixture()
        duplicate = fixture.final_bytes.rstrip(b"\n")[:-1] + b',"schema":"d16-held-final-v1"}\n'
        self.assertEqual(json.loads(duplicate)["schema"], "d16-held-final-v1")
        fixture.final_bytes = duplicate
        fixture.final_frame = (b"D16-HELD-FINAL " + NONCE.encode() + b" "
            + hashlib.sha256(duplicate).hexdigest().encode() + b"\n")
        with self.assertRaises(CustodyError):
            decode_final_evidence(**fixture.args())

    def test_healthy_candidate_requires_observer_and_historical_ppid_absence(self):
        fixture = Fixture()
        fixture.retained["observer"] = None
        fixture.refresh()
        with self.assertRaises(CustodyError):
            decode_final_evidence(**fixture.args())

        fixture = Fixture()
        census = fixture.retained["census"]["final_evidence"]
        census["rows"][501] = (301, 500, 501)
        census["sessions"][501] = 501
        fixture.retained["session_evidence"][-1]["rows"][501] = (301, 500, 501)
        fixture.retained["session_evidence"][-1]["sessions"][501] = 501
        fixture.retained["originals"][-3]["stdout"] += b"501 301 500 501\n"
        fixture.refresh()
        with self.assertRaises(CustodyError):
            decode_final_evidence(**fixture.args())

    def test_final_boot_must_stay_registered_and_historical_pids_must_not_reappear(self):
        fixture = Fixture()
        wrong_boot = b"22345678-1234-4234-8234-123456789abc\n"
        fixture.retained["originals"][-1]["stdout"] = wrong_boot
        fixture.retained["census"]["final_evidence"]["after"]["stdout"] = wrong_boot
        fixture.refresh()
        with self.assertRaises(CustodyError):
            decode_final_evidence(**fixture.args())

        fixture = Fixture()
        census = fixture.retained["census"]["final_evidence"]
        census["rows"][301] = (1, 400, 503)
        census["sessions"][301] = 400
        fixture.retained["session_evidence"][-1]["rows"][301] = (1, 400, 503)
        fixture.retained["session_evidence"][-1]["sessions"][301] = 400
        fixture.retained["originals"][-3]["stdout"] += b"301 1 400 503\n"
        fixture.refresh()
        with self.assertRaises(CustodyError):
            decode_final_evidence(**fixture.args())

    def test_later_final_holder_probe_cannot_be_replaced_by_earlier_clear_probe(self):
        fixture = Fixture()
        earlier_clear = dict(fixture.retained["originals"][-2])
        earlier_clear["pid"] = 705
        earlier_clear["original"] = 10705
        earlier_clear["original_handles"] = dict(stdin=706, stdout=707, stderr=708)
        earlier_clear["start_ns"], earlier_clear["end_ns"] = 45, 47
        fixture.retained["originals"].insert(-4, earlier_clear)
        fixture.retained["originals"][-2]["argv"] = ["/usr/sbin/lsof", "-t", "+D", "/other/state"]
        self.assertEqual(earlier_clear["argv"], ["/usr/sbin/lsof", "-t", "+D", BASE + "/state"])
        self.assertEqual([item["argv"] for item in fixture.retained["originals"][-4:]],
            [BOOT, NUMERIC, ["/usr/sbin/lsof", "-t", "+D", "/other/state"], BOOT])
        fixture.refresh()
        with self.assertRaises(CustodyError):
            decode_final_evidence(**fixture.args())

    def test_malformed_producer_tags_refuse(self):
        fixture = Fixture()
        tagged = json.loads(fixture.retained_bytes)
        tagged["observer"]["stdout"] = {"$bytes": "!!!!"}
        malformed = json.dumps(tagged, sort_keys=True, separators=(",", ":"),
                               ensure_ascii=True).encode("ascii") + b"\n"
        fixture.replace_retained_bytes(malformed)
        with self.assertRaises(CustodyError):
            decode_final_evidence(**fixture.args())

        fixture = Fixture()
        tagged = json.loads(fixture.retained_bytes)
        tagged["census"]["final_evidence"]["rows"]["$intmap"].append(
            tagged["census"]["final_evidence"]["rows"]["$intmap"][0])
        malformed = json.dumps(tagged, sort_keys=True, separators=(",", ":"),
                               ensure_ascii=True).encode("ascii") + b"\n"
        fixture.replace_retained_bytes(malformed)
        with self.assertRaises(CustodyError):
            decode_final_evidence(**fixture.args())

    def test_boot_binding_role_identity_and_closed_final_schema_refuse(self):
        mutations = (
            lambda f: f.final.update(registered_boot="22345678-1234-4234-8234-123456789abc"),
            lambda f: f.retained["roles"]["owner"].update(boot="22345678-1234-4234-8234-123456789abc"),
            lambda f: f.retained["roles"]["writer"].update(pid=301),
            lambda f: f.final.update(extra=True),
        )
        for mutate in mutations:
            with self.subTest(mutate=mutate):
                fixture = Fixture()
                mutate(fixture)
                fixture.refresh()
                with self.assertRaises(CustodyError):
                    decode_final_evidence(**fixture.args())

        fixture = Fixture()
        fixture.final["retained_evidence_sha256"] = None
        fixture.final_bytes = encode(fixture.final)
        fixture.final_frame = (b"D16-HELD-FINAL " + NONCE.encode() + b" "
            + hashlib.sha256(fixture.final_bytes).hexdigest().encode() + b"\n")
        with self.assertRaises(CustodyError):
            decode_final_evidence(**fixture.args())


if __name__ == "__main__":
    unittest.main()
