"""Fake-only tests for bounded held-writer no-claim observations."""

import errno
import hashlib
import stat
import unittest
from dataclasses import replace
from types import SimpleNamespace

from d16_runtime.held_writer_owner_handoff import Context, Handoff, Ports
from d16_runtime.held_writer_private_claim import Binding
from d16_runtime.held_writer_no_claim_evidence import Probe
from d16_runtime.policy import CustodyError


class FakeFS:
    def __init__(self, *, absent=True, failure=None, drift_at=None, fd_drift_at=None):
        self.calls = []
        self.absent = absent
        self.failure = failure
        self.drift_at = drift_at
        self.fd_drift_at = fd_drift_at

    @staticmethod
    def _parent(ino=10):
        return SimpleNamespace(st_dev=1, st_ino=ino, st_uid=503,
                               st_mode=stat.S_IFDIR | 0o700)

    def fstat(self, fd):
        self.calls.append(("fstat", fd))
        return self._parent(99 if self.fd_drift_at == len(self.calls) else 10)

    def path_stat(self, path):
        self.calls.append(("path_stat", path))
        if self.drift_at == len(self.calls):
            return self._parent(99)
        return self._parent()

    def stat(self, name, *, dir_fd, follow_symlinks):
        self.calls.append(("stat", name, dir_fd, follow_symlinks))
        index = sum(call[0] == "stat" for call in self.calls)
        if self.failure is not None and index == self.failure[0]:
            raise self.failure[1]
        if not self.absent and (self.failure is None or index != self.failure[0]):
            return SimpleNamespace(st_dev=1, st_ino=70, st_uid=503,
                                   st_mode=stat.S_IFREG | 0o600)
        raise FileNotFoundError(errno.ENOENT, "missing", name)


def binding():
    sources = tuple((name, data, hashlib.sha256(data).hexdigest()) for name, data in (
        ("fake_agent.py", b"fake"), ("held_case.py", b"held"), ("case.py", b"case")))
    return Binding("/private/run", (1, 10, 503, stat.S_IFDIR | 0o700),
        "claim-one", "case-one", "recorder-one", "a" * 64, "b" * 32,
        "session", "boot", "/private/ctl", "c" * 64,
        "/private/observer", "d" * 64, "e" * 40, sources, object())


class NoClaimEvidenceTests(unittest.TestCase):
    def make_probe(self, *, fs=None, phase="inner_pre_claim"):
        b = binding()
        context = Context(b)
        ports = Ports(*([lambda *_args, **_kwargs: None] * len(Ports.__dataclass_fields__)))
        guard = Handoff(ports, context)
        fs = fs or FakeFS()
        probe = Probe(context, b, attempt="1" * 32,
            packet_sha256=b.packet_sha256, lane_nonce=b.lane_nonce,
            parent_fd=8, phase=phase, filesystem=fs, guard=guard)
        return probe, fs, context

    def observe(self, probe, context, **changes):
        args = dict(attempt=probe.attempt, packet_sha256=probe.packet_sha256,
                    lane_nonce=probe.lane_nonce, phase=probe.phase)
        args.update(changes)
        return probe.observe(context, **args)

    def test_exact_enoent_twice_for_each_name_is_positive_bounded_receipt(self):
        probe, fs, context = self.make_probe()
        receipt = self.observe(probe, context)
        self.assertIs(receipt.context, context)
        self.assertIs(receipt.binding, probe.binding)
        self.assertEqual(receipt.phase, "inner_pre_claim")
        self.assertEqual(receipt.parent_fd, 8)
        self.assertEqual([c[1] for c in fs.calls if c[0] == "stat"],
                         ["claim-one", "case-one", "recorder-one"] * 2)
        self.assertEqual(len([c for c in fs.calls if c[0] == "stat"]), 6)
        self.assertEqual(len(receipt.observations), len(fs.calls))
        self.assertTrue(all(row[0] in ("fstat", "path_stat", "stat")
                            for row in receipt.observations))
        self.assertFalse(any(row[0] in ("open", "close") for row in receipt.observations))

    def test_present_or_non_enoent_error_is_not_absence_even_if_later_state_is_absent(self):
        for fs in (FakeFS(absent=False),
                   FakeFS(failure=(1, PermissionError(errno.EACCES, "denied")))):
            with self.subTest(fs=fs):
                probe, _, context = self.make_probe(fs=fs)
                with self.assertRaises(CustodyError):
                    self.observe(probe, context)
                # The failure is terminal; no second-round sample can erase it.
                self.assertEqual(len([c for c in fs.calls if c[0] == "stat"]), 1)
                with self.assertRaises(CustodyError):
                    self.observe(probe, context)
                self.assertEqual(len([c for c in fs.calls if c[0] == "stat"]), 1)

    def test_named_parent_or_open_descriptor_identity_drift_refuses(self):
        for fs in (FakeFS(drift_at=2), FakeFS(drift_at=7), FakeFS(fd_drift_at=1)):
            with self.subTest(fs=fs):
                probe, _, context = self.make_probe(fs=fs)
                with self.assertRaises(CustodyError):
                    self.observe(probe, context)
                self.assertLessEqual(sum(c[0] == "stat" for c in fs.calls), 3)

    def test_context_attempt_packet_lane_phase_and_alias_mismatches_refuse(self):
        cases = (
            (Context(binding()), {}),
            (None, {"attempt": "2" * 32}),
            (None, {"packet_sha256": "f" * 64}),
            (None, {"lane_nonce": "f" * 32}),
            (None, {"phase": "wrapper_post_inner"}),
        )
        for context_override, changes in cases:
            with self.subTest(changes=changes):
                probe, fs, context = self.make_probe()
                with self.assertRaises(CustodyError):
                    self.observe(probe, context_override or context, **changes)
                self.assertEqual(fs.calls, [])
        b = replace(binding(), claim_name="claim-one", case_name="claim-one")
        context = Context(b)
        ports = Ports(*([lambda *_args, **_kwargs: None] * len(Ports.__dataclass_fields__)))
        with self.assertRaises(CustodyError):
            Probe(context, b, attempt="1" * 32, packet_sha256=b.packet_sha256,
                lane_nonce=b.lane_nonce, parent_fd=8, phase="inner_pre_claim",
                filesystem=FakeFS(), guard=Handoff(ports, context))

    def test_first_interrupt_is_latched_with_raw_evidence_and_stops_sampling(self):
        interrupt = KeyboardInterrupt("stop")
        fs = FakeFS(failure=(2, interrupt))
        probe, _, context = self.make_probe(fs=fs)
        with self.assertRaises(KeyboardInterrupt) as raised:
            self.observe(probe, context)
        self.assertIs(raised.exception, interrupt)
        self.assertIs(probe.guard.interruption, interrupt)
        self.assertIs(probe.refusal, interrupt)
        self.assertEqual(len([c for c in fs.calls if c[0] == "stat"]), 2)
        self.assertEqual(probe.observations[-1][0:4],
                         ("stat", ("case-one",), (("dir_fd", 8), ("follow_symlinks", False)), "exception"))
        with self.assertRaises(CustodyError):
            self.observe(probe, context)
        self.assertEqual(len([c for c in fs.calls if c[0] == "stat"]), 2)
        self.assertFalse(any(c[0] in ("open", "close") for c in fs.calls))


if __name__ == "__main__":
    unittest.main()
