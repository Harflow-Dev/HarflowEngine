"""Synthetic regressions for the offline release observer adapter."""

import hashlib
import unittest

from d16_runtime.release_observer_evidence import decode_observation


BOOT = "123e4567-e89b-12d3-a456-426614174000"
OTHER_BOOT = "123e4567-e89b-12d3-a456-426614174001"
OBSERVER = "a" * 64
REGISTRATION = "b" * 64
PID = 4242
PATH = "/usr/bin/python3"


def pins(*, role="writer", identity=None, case_id="case-1", observer=OBSERVER,
         registration=REGISTRATION):
    return {
        "case_id": case_id,
        "observer_sha256": observer,
        "sealed_registration_sha256": registration,
        "role": role,
        "identity": identity or {
            "pid": PID, "start_seconds": 1700000000, "start_microseconds": 123456,
            "boot": BOOT, "ppid": 4000, "pgid": 4100, "session": 4200,
            "executable": PATH,
        },
    }


def boot_probe(start, end, boot=BOOT, *, argv=None, stdout=None, stderr=b"", status=0,
               stdout_eof=True, stderr_eof=True):
    return {
        "start_ns": start, "end_ns": end,
        "argv": ["/usr/sbin/sysctl", "-n", "kern.bootsessionuuid"] if argv is None else argv,
        "stdout": (boot.upper() + "\n").encode("ascii") if stdout is None else stdout,
        "stderr": stderr, "exit_status": status,
        "stdout_eof": stdout_eof, "stderr_eof": stderr_eof,
    }


def exchange(request, reply, start=3, end=4):
    return {"start_ns": start, "end_ns": end, "request": request, "reply": reply}


def bracket(*, request=None, reply=None, case_id="case-1", observer=OBSERVER,
            registration=REGISTRATION, before=None, after=None, wire=None):
    return {
        "case_id": case_id, "observer_sha256": observer,
        "sealed_registration_sha256": registration,
        "before": boot_probe(1, 2) if before is None else before,
        "exchange": exchange(request, reply) if wire is None else wire,
        "after": boot_probe(5, 6) if after is None else after,
    }


def sample_reply(*, pid=PID, sec=1700000000, micro=123456, boot=BOOT,
                 ppid=4000, pgid=4100, session=4200, zombie=0, path=PATH):
    path_hex = path.encode("ascii").hex()
    return (f"D16/1 sample {pid} {sec} {micro} {boot} {ppid} {pgid} "
            f"{session} {zombie} {path_hex}\n").encode("ascii")


def decode(role, request, reply, *, identity=None, **bracket_args):
    selected = pins(role=role, identity=identity)
    return decode_observation(selected, bracket(request=request, reply=reply, **bracket_args))


class ReleaseObserverEvidenceTests(unittest.TestCase):
    def rejected(self, role, request, reply, *, identity=None, **bracket_args):
        with self.assertRaises(ValueError):
            decode(role, request, reply, identity=identity, **bracket_args)

    def test_sample_live_and_synthetic_zombie_emit_only_observation_fields(self):
        request = f"sample {PID}\n".encode()
        for zombie, status in ((0, "matching_live"), (1, "matching_exited")):
            with self.subTest(zombie=zombie):
                result = decode("writer", request, sample_reply(zombie=zombie))
                self.assertEqual(result, {
                    "case_id": "case-1", "role": "writer", "pid": PID,
                    "observer_sha256": OBSERVER,
                    "sealed_registration_sha256": REGISTRATION, "boot": BOOT,
                    "start_ns": 1, "end_ns": 6,
                    "request_sha256": hashlib.sha256(request).hexdigest(),
                    "reply_sha256": hashlib.sha256(sample_reply(zombie=zombie)).hexdigest(),
                    "status": status, "pending_helper_pid": None, "release_wait": "unknown",
                })
                self.assertFalse({"uid", "errno", "task_status", "action", "authorized"} & result.keys())
        with self.assertRaisesRegex(ValueError, "^wire$"):
            decode("writer", request, sample_reply(boot=BOOT.upper()))

    def test_observe_statuses_remain_distinct_and_only_dead_is_absence(self):
        request = b"observe owner\n"
        for token, expected in (("Dead", "observed_absent"), ("Mismatch", "mismatch"),
                                ("Unknown", "unknown"), ("Exited", "reported_exited"),
                                ("Matching", "reported_matching")):
            with self.subTest(token=token):
                result = decode("owner", request, f"D16/1 observation {token}\n".encode())
                self.assertEqual(result["status"], expected)
                self.assertEqual(result["release_wait"], "unknown")

    def test_refusal_families_and_pending_helper_are_preserved(self):
        for role, request in (("fake", f"sample {PID}\n".encode()),
                              ("owner", b"observe owner\n")):
            self.assertEqual(decode(role, request, b"D16/1 refused\n")["status"], "refused")
            pending = decode(role, request, b"D16/1 refused pending-helper 4321\n")
            self.assertEqual(pending["status"], "pending_helper")
            self.assertEqual(pending["pending_helper_pid"], 4321)
            self.assertEqual(pending["pid"], PID)

    def test_wrong_registered_boot_refuses_even_for_dead(self):
        with self.assertRaisesRegex(ValueError, "^boot$"):
            decode("owner", b"observe owner\n", b"D16/1 observation Dead\n",
                   before=boot_probe(1, 2, OTHER_BOOT))
        with self.assertRaisesRegex(ValueError, "^boot$"):
            decode("owner", b"observe owner\n", b"D16/1 observation Dead\n",
                   after=boot_probe(5, 6, OTHER_BOOT))

    def test_registered_identity_must_match_complete_sample(self):
        request = f"sample {PID}\n".encode()
        for changes in ({"pid": PID + 1}, {"sec": 1700000001}, {"micro": 1},
                        {"boot": OTHER_BOOT}, {"ppid": 4001}, {"pgid": 4101},
                        {"session": 4201}, {"path": "/usr/bin/other"}):
            with self.subTest(changes=changes):
                with self.assertRaisesRegex(ValueError, "^identity$"):
                    decode("writer", request, sample_reply(**changes))

    def test_only_supported_exact_request_reply_pairs_are_admitted(self):
        self.rejected("owner", b"observe owner\n", sample_reply())
        self.rejected("writer", f"sample {PID}\n".encode(), b"D16/1 observation Dead\n")
        self.rejected("fake", f"sample {PID}\n".encode(), b"D16/1 refused pending-helper 1\n")
        self.rejected("owner", b"register owner\n", b"D16/1 refused\n")
        self.rejected("owner", b"observe writer\n", b"D16/1 observation Dead\n")
        for reply in (b"D16/1 refused\nextra\n", b"prefix D16/1 refused\n",
                      b"D16/1 unknown\n", b"D16/1 refused pending-helper 01\n",
                      b"D16/1 refused pending-helper 1\n"):
            self.rejected("owner", b"observe owner\n", reply)

    def test_source_pins_are_checked_before_exchange_and_cannot_be_swapped(self):
        request, reply = b"observe owner\n", b"D16/1 observation Dead\n"
        for changed in ({"case_id": "other"}, {"observer": "c" * 64},
                        {"registration": "d" * 64}):
            args = {"case_id": "case-1", "observer": OBSERVER, "registration": REGISTRATION}
            args.update(changed)
            self.rejected("owner", request, reply, **args)
        valid = decode_observation(pins(role="owner"), bracket(request=request, reply=reply))
        self.assertEqual(valid["status"], "observed_absent")
        changed_pin = pins(role="owner", observer="c" * 64)
        with self.assertRaisesRegex(ValueError, "^source$"):
            decode_observation(changed_pin, bracket(request=request, reply=reply))

    def test_bracket_order_boot_probe_wait_and_wire_bounds_fail_closed(self):
        request, reply = b"observe owner\n", b"D16/1 observation Dead\n"
        invalid = [
            {"wire": exchange(request, reply, 2, 4)},
            {"wire": exchange(request, reply, 3, 3)},
            {"before": boot_probe(1, 2, argv=["sysctl", "-n", "kern.bootsessionuuid"])},
            {"before": boot_probe(1, 2, status=1)},
            {"before": boot_probe(1, 2, stdout_eof=False)},
            {"before": boot_probe(1, 2, stderr_eof=False)},
            {"before": boot_probe(1, 2, stderr=b"warning")},
            {"before": boot_probe(1, 2, stdout=b"123e4567-e89b-12d3-a456-426614174000")},
            {"before": boot_probe(1, 2, stdout=(BOOT[:9] + BOOT[9].upper() + BOOT[10:] + "\n").encode())},
        ]
        for args in invalid:
            with self.subTest(args=args):
                self.rejected("owner", request, reply, **args)
        self.assertEqual(decode("owner", request, reply)["status"], "observed_absent")
        with self.assertRaisesRegex(ValueError, "^wire$"):
            decode("owner", request, b"A" * 8192 + b"\n")
        for wire in (exchange(request, reply, 3, 5), exchange(request, reply, 0, 4),
                     exchange(request, reply, 3, (1 << 63) + 1)):
            with self.subTest(wire=wire), self.assertRaisesRegex(ValueError, "^order$"):
                decode_observation(pins(role="owner"), bracket(wire=wire))

    def test_exact_builtin_types_and_pin_shapes_are_required(self):
        request, reply = b"observe owner\n", b"D16/1 observation Dead\n"
        valid = pins(role="owner")
        invalid_pins = [
            list(valid.items()), {**valid, "extra": 1}, {**valid, "role": "Writer"},
            {**valid, "case_id": "../case"}, {**valid, "observer_sha256": "A" * 64},
            {**valid, "sealed_registration_sha256": REGISTRATION[:-1]},
            {**valid, "case_id": 7},
        ]
        bad_identity_fields = [
            {"pid": True}, {"pid": 1}, {"pid": 1 << 31}, {"start_seconds": 0},
            {"start_microseconds": 1000000}, {"pgid": 0}, {"session": -1},
            {"ppid": -1}, {"boot": BOOT.upper()}, {"executable": "relative/path"},
            {"executable": "/usr/bin/../bin/python"}, {"executable": "/usr/bin/py\nthon"},
        ]
        for value in invalid_pins:
            with self.subTest(pin=value), self.assertRaisesRegex(ValueError, "^pin$"):
                decode_observation(value, bracket(request=request, reply=reply))
        for malformed in ({**valid["identity"], "extra": "value"},
                          {**valid["identity"], 1: "non-string-key"}):
            with self.subTest(identity_shape=malformed), self.assertRaisesRegex(ValueError, "^pin$"):
                decode_observation({**valid, "identity": malformed},
                                   bracket(request=request, reply=reply))
        for changed in bad_identity_fields:
            identity = dict(valid["identity"])
            identity.update(changed)
            with self.subTest(identity=changed), self.assertRaisesRegex(ValueError, "^pin$"):
                decode_observation({**valid, "identity": identity},
                                   bracket(request=request, reply=reply))
        for bad in (bytearray(reply), memoryview(reply), "D16/1 observation Dead\n"):
            with self.subTest(wire_type=type(bad)), self.assertRaises(ValueError):
                decode_observation(valid, bracket(request=request, reply=bad))
        malformed_brackets = [
            {"wire": {"start_ns": True, "end_ns": 4, "request": request, "reply": reply}},
            {"wire": {"start_ns": 3, "end_ns": 4, "request": bytearray(request), "reply": reply}},
            {"wire": {"start_ns": 3, "end_ns": 4, "request": request, "reply": reply,
                      "extra": None}},
            {"before": {**boot_probe(1, 2), "exit_status": False}},
            {"after": {**boot_probe(5, 6), "argv": ("/usr/sbin/sysctl", "-n",
                                                       "kern.bootsessionuuid")}},
        ]
        for args in malformed_brackets:
            with self.subTest(bracket_shape=args), self.assertRaises(ValueError):
                decode_observation(valid, bracket(request=request, reply=reply, **args))

    def test_legacy_shorthand_and_claims_are_not_synthesized(self):
        for reply in (b"Dead\n", b"Unknown\n", b"D16 Dead\n", b"D16/0 observation Dead\n"):
            self.rejected("owner", b"observe owner\n", reply)
        result = decode("owner", b"observe owner\n", b"D16/1 observation Dead\n")
        for forbidden in ("uid", "errno", "task_status", "wait_status", "authorized",
                          "cleanup_permitted", "final_absence", "action"):
            self.assertNotIn(forbidden, result)


if __name__ == "__main__":
    unittest.main()
