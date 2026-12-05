"""Fake-only composition checks for the conditional owner lane bridge."""

import hashlib
import unittest
from dataclasses import replace

import test_d16_held_writer_inner_child as child_tests
import test_d16_held_writer_lane_proof as proof_tests
from test_d16_held_writer_lane_proof import Fixture as ProofFixture
from test_d16_held_writer_lane_probe import CaptureHarness
from test_d16_held_writer_native_lane import FakeFS

from d16_runtime.held_writer_lane import (
    BoundLock, Disposition, FileIdentity, LaneBinding, Probe, ProcessIdentity,
)
from d16_runtime.held_writer_lane_owner_bridge import SyntheticLaneBridge
from d16_runtime.held_writer_native_lane import (
    NativeLanePorts, ParentBinding, RemovalUncertain,
)
from d16_runtime.held_writer_owner_session import lane_process_identity


class BridgeFixture:
    def __init__(self, *, probe_stdout=b"", probe_status=0x0100,
                 fs_options=None, clock_values=None, next_probe=None,
                 sleep_error=None, deadline_ns=100,
                 disposition=Disposition.SETTLED_HEALTHY, private_binding=None,
                 child_pid=202, child_birth=(2345, 678901)):
        self.old_boot = child_tests.BOOT
        child_tests.BOOT = proof_tests.BOOT
        self.owner = child_tests.Fixture(raw_status=disposition.value << 8,
            context_binding=private_binding, child_pid=child_pid,
            child_birth=child_birth)
        self.context, self.guard = self.owner.context, self.owner.handoff
        self.spec, self.outer = self.owner.spec, self.owner.outer
        self.packet, self.nonce = child_tests.PACKET, child_tests.NONCE

        self.fs = FakeFS(**(fs_options or {}))
        self.wrapper = lane_process_identity(self.outer.identity)
        self.native = NativeLanePorts(
            self.fs,
            ParentBinding(self.fs.workspace, self.fs.workspace_stat.identity, lambda: True),
            ParentBinding(self.fs.private, self.fs.private_stat.identity, lambda: True),
            self.wrapper,
            child_tests.LABEL,
            lambda: "2026-12-04T12:00:00Z",
        )
        expected_binding = LaneBinding(
            self.packet, self.nonce, self.wrapper, FileIdentity(1, 20),
            FileIdentity(1, 21),
            f"{child_tests.LABEL} 2026-12-04T12:00:00Z pid={self.wrapper.pid}\n".encode(),
        )
        self.lock = BoundLock(expected_binding, self.fs.workspace, object())

        self.probe_harness = CaptureHarness(
            stdout=probe_stdout, wait_status=probe_status,
        )
        self.next_probe = next_probe
        def audit(_receipt):
            if self.next_probe is not None:
                stdout, status = self.next_probe
                self.probe_harness.output = {
                    self.probe_harness.out: bytearray(stdout),
                    self.probe_harness.err: bytearray(),
                }
                self.probe_harness.wait_status = status
                self.next_probe = None
            return True
        self.probe = self.probe_harness.probe(audit=audit)

        child_identity = ProcessIdentity(child_pid, 503,
            f"{child_birth[0]}.{child_birth[1]:06d}", proof_tests.BOOT)
        self.proof = ProofFixture(disposition,
            pre_effect_settled=disposition is Disposition.PRE_EFFECT_REFUSAL)
        self.payload = replace(self.proof.payload,
            binding=expected_binding, child=child_identity)
        from d16_runtime.held_writer_lane_proof import encode_payload
        self.proof_bytes = encode_payload(self.payload)
        self.marker = (b"D16-HELD-LANE " + self.nonce.encode() + b" "
                       + hashlib.sha256(self.proof_bytes).hexdigest().encode() + b"\n")
        owner_child = self.owner.child
        def read(stream, _size):
            if stream is owner_child.stdout and self.marker:
                data, self.marker = self.marker, b""
                return data
            return b""
        self.owner.read = read
        self.child = self.owner.make_child()

        self.provider_calls, self.reader_calls, self.evidence_order = [], [], []
        chain = self.proof.expected.collector_chain_original
        if chain is not None:
            chain = replace(chain, parent=child_identity.pid)
        self.expected = replace(self.proof.expected, payload=self.payload,
                                collector_chain_original=chain)
        def provider(context, lock, fixture, issued):
            self.evidence_order.append("expected")
            self.provider_calls.append((context, lock, fixture, issued))
            return self.expected
        def reader(context, lock, issued):
            self.evidence_order.append("reader")
            self.reader_calls.append((context, lock, issued))
            return self.proof_bytes
        self.provider, self.reader = provider, reader

        if clock_values is None:
            self.clock_values = iter([10, 11, 12, 13, 14, 15, 16, 17, 18, 19])
            self.now = lambda: next(self.clock_values, 19)
        else:
            self.now = clock_values
        def sleep(_seconds):
            if sleep_error is not None:
                raise sleep_error
        self.bridge = SyntheticLaneBridge(
            spec=self.spec, context=self.context, guard=self.guard,
            outer=self.outer, native=self.native, child=self.child,
            probe=self.probe, fixture=self.expected, expected_provider=self.provider,
            proof_reader=self.reader, now_ns=self.now, deadline_ns=deadline_ns,
            sleep=sleep, clock_domain="monotonic",
        )

    def close(self):
        child_tests.BOOT = self.old_boot

    def run(self):
        return self.bridge(self.spec)


class SyntheticLaneBridgeTests(unittest.TestCase):
    def test_positive_release_uses_one_independent_provider_before_reader(self):
        f = BridgeFixture()
        try:
            result = f.run()
            self.assertIs(type(result.raw), type(f.bridge.raw))
            self.assertIs(result.raw, f.bridge.raw)
            self.assertIs(result.proof.result, result.raw)
            self.assertEqual(result.proof.code, 80)
            self.assertIs(f.bridge.raw.release, f.bridge.audit.proof)
            self.assertIs(f.bridge.audit.child_wait, f.child.original_wait)
            self.assertEqual(f.bridge.raw.release.child, f.child.identity)
            self.assertEqual(f.bridge.raw.diagnosis, "released")
            self.assertEqual(len(f.provider_calls), 1)
            self.assertEqual(len(f.reader_calls), 1)
            self.assertEqual(f.evidence_order, ["expected", "reader"])
            self.assertIs(f.provider_calls[0][0], f.context)
            self.assertIs(f.provider_calls[0][1], f.native.lock)
            self.assertIs(f.provider_calls[0][2], f.expected)
            self.assertIs(f.provider_calls[0][3], f.child.identity)
            self.assertIs(f.reader_calls[0][1], f.native.lock)
            self.assertIs(f.reader_calls[0][2], f.child.identity)
            self.assertTrue(f.native.removed)
            self.assertEqual(f.native.post_rmdir_state, "absent")
            with self.assertRaises(Exception):
                f.run()
            self.assertEqual(len(f.provider_calls), 1)
        finally:
            f.close()

    def test_settled_failed_and_pre_effect_82_keep_their_disposition(self):
        for disposition in (Disposition.SETTLED_FAILED, Disposition.PRE_EFFECT_REFUSAL):
            with self.subTest(disposition=disposition):
                f = BridgeFixture(disposition=disposition)
                try:
                    result = f.run()
                    self.assertIsNotNone(result.proof)
                    self.assertEqual(result.proof.code, disposition.value)
                    self.assertEqual(result.raw.release.disposition, disposition)
                    self.assertIs(result.proof.result, result.raw)
                    self.assertEqual(f.native.post_rmdir_state, "absent")
                finally:
                    f.close()

    def test_known_busy_unknown_and_foreign_collision_have_distinct_proofless_results(self):
        cases = (
            (dict(probe_stdout=b"701\n", probe_status=0), "initial-busy"),
            (dict(probe_stdout=b"", probe_status=0), "initial-unknown"),
            (dict(probe_stdout=b"", probe_status=0x0100,
                  fs_options={"mkdir_errno": 17}), "foreign-lock-collision"),
        )
        for options, diagnosis in cases:
            with self.subTest(diagnosis=diagnosis):
                f = BridgeFixture(**options)
                try:
                    result = f.run()
                    self.assertIsNone(result.proof)
                    self.assertEqual(result.raw.diagnosis, diagnosis)
                    self.assertIsNotNone(result.raw.probe_receipt)
                    self.assertEqual(f.provider_calls, [])
                    self.assertEqual(f.reader_calls, [])
                finally:
                    f.close()

    def test_invalid_proof_and_audit_or_removal_failure_never_publish_lane_proof(self):
        for options, expected_diagnosis in (
            ({"proof_mutator": True}, "exception"),
            ({"fs_options": {"audit_short_write": 0}}, "exception"),
            ({"fs_options": {"fail": "unlink"}}, "removal-uncertain"),
        ):
            with self.subTest(options=options):
                opts = dict(options)
                f = BridgeFixture(fs_options=opts.pop("fs_options", None))
                try:
                    if opts.get("proof_mutator"):
                        f.reader = lambda *_args: b"not-json"
                        f.bridge.proof_reader = f.reader
                    result = f.run()
                    self.assertIsNone(result.proof)
                    self.assertEqual(result.raw.diagnosis, expected_diagnosis)
                    self.assertIsNotNone(f.native.lock)
                    if expected_diagnosis == "removal-uncertain":
                        self.assertIsInstance(f.native.refusal, RemovalUncertain)
                finally:
                    f.close()

    def test_post_lock_deadline_and_first_interruption_keep_original_custody(self):
        f = BridgeFixture(probe_stdout=b"", probe_status=0x0100,
                          next_probe=(b"701\n", 0),
                          clock_values=iter([10, 11]).__next__,
                          deadline_ns=30_000_000_011)
        try:
            result = f.run()
            self.assertIsNone(result.proof)
            self.assertEqual(result.raw.diagnosis, "busy-expired")
            self.assertIsNotNone(result.raw.expiry)
            self.assertIsNotNone(result.raw.probe_receipt)
            self.assertIsNotNone(f.native.lock)
            self.assertEqual(f.provider_calls, [])
            self.assertEqual(f.bridge.raw.expiry.args,
                             ("full busy sleep exceeds deadline",))
        finally:
            f.close()

        f = BridgeFixture(probe_stdout=b"", probe_status=0x0100,
                          next_probe=(b"701\n", 0),
                          clock_values=iter([1, 2, 30_000_000_003]).__next__,
                          deadline_ns=30_000_000_003)
        try:
            result = f.run()
            self.assertIsNone(result.proof)
            self.assertEqual(result.raw.diagnosis, "busy-expired")
            self.assertEqual(result.raw.expiry.args, ("post-lock probe deadline",))
            self.assertIs(result.raw.probe_receipt, f.probe.current)
            self.assertIs(result.raw.probe_receipt.state, Probe.BUSY)
            self.assertIsNotNone(f.native.lock)
            self.assertEqual(f.provider_calls, [])
        finally:
            f.close()

        f = BridgeFixture(fs_options={"interrupt_at": "unlink"})
        try:
            with self.assertRaises(KeyboardInterrupt) as raised:
                f.run()
            self.assertIs(raised.exception, f.guard.interruption)
            self.assertIsNotNone(f.native.lock)
            self.assertTrue(f.native.unlink_attempted)
            self.assertFalse(f.native.removed)
            self.assertFalse(f.native.rmdir_attempted)
            self.assertIsNotNone(f.bridge.raw)
            self.assertIs(f.bridge.raw.exception, raised.exception)
        finally:
            f.close()


if __name__ == "__main__":
    unittest.main()
