"""Fake-only checks for the committed lane bridge admission boundary."""

import unittest
import hashlib
import stat
from dataclasses import replace

import test_d16_held_writer_lane_owner_bridge as owner_tests
import test_d16_held_writer_lane_proof as proof_tests

from d16_runtime.held_writer_committed_io import ArtifactIO, Namespace
from d16_runtime.held_writer_committed_transaction import Context, publish
from d16_runtime.held_writer_committed_lane_bridge import CommittedLaneBridge
from d16_runtime.held_writer_lane import Disposition
from d16_runtime.policy import CustodyError
from test_d16_held_writer_committed_artifacts import FakeFS, guard_for, fixture as artifact_fixture
from test_d16_held_writer_lane_proof import CASE_NONCE


ATTEMPT = "fedcba9876543210fedcba9876543210"


class CommittedLaneBridgeTests(unittest.TestCase):
    def bridge(self, fixture, provider, authority=lambda *_: None, attempt=ATTEMPT):
        return CommittedLaneBridge(
            spec=fixture.spec, context=fixture.context, guard=fixture.guard,
            outer=fixture.outer, native=fixture.native, child=fixture.child,
            probe=fixture.probe, fixture=None, now_ns=fixture.now,
            deadline_ns=fixture.bridge.deadline_ns, sleep=fixture.bridge.sleep_port,
            clock_domain=fixture.bridge.clock_domain, attempt=attempt,
            artifact_io_provider=provider, authenticate_artifacts=authority)

    def committed_setup(self, disposition=Disposition.SETTLED_HEALTHY,
                        parent_inode=11, *, child_pid=202,
                        child_birth=(2345, 678901)):
        fs = FakeFS()
        binding = artifact_fixture()[1]
        binding = replace(binding,
            parent_identity=(1, parent_inode, 503, stat.S_IFDIR | 0o700),
            boot=proof_tests.BOOT)
        fs.nodes[10].st_ino = parent_inode
        original_close = fs.close
        def nonreusing_close(fd):
            original_close(fd)
            fs.free_fds.clear()
        fs.close = nonreusing_close
        for fd, inode in ((11, 13), (12, 14)):
            fs.nodes[fd] = fs._node(1, inode, directory=True, mode=0o700)
            fs.names[fd] = {}
            fs.handles[fd] = fd
        fs.names[10][binding.case_name] = 11
        fs.names[10][binding.recorder_name] = 12
        namespaces = (Namespace("parent", 10, binding.parent_identity),
            Namespace("case", 11, (1, 13, 503, stat.S_IFDIR | 0o700)),
            Namespace("recorder", 12, (1, 14, 503, stat.S_IFDIR | 0o700)))
        for parent_fd, leaf, raw, inode in (
                (10, binding.claim_name, b"claim", 30),
                (12, "held-guardian-transport.json", b"transport", 31),
                (11, ".d16-case", CASE_NONCE.encode("ascii"), 32),
                (11, "spec.json", b"spec", 33),
                (11, "held-ready.json", b"ready", 34),
                (12, "held-final.json", b"final", 35),
                (12, "held-retained.json", b"retained", 36)):
            fd = fs.next_fd
            fs.next_fd += 1
            fs.nodes[fd] = fs._node(1, inode, data=raw, mode=0o600)
            fs.names[parent_fd][leaf] = fd
            fs.handles[fd] = fd
        io = ArtifactIO(binding, namespaces, filesystem=fs, guard=guard_for(binding))
        common = owner_tests.BridgeFixture(disposition=disposition,
            private_binding=binding, child_pid=child_pid, child_birth=child_birth)
        io.guard = common.guard
        io.fs.owner.guard = common.guard
        return common, fs, binding, io

    def run_committed(self, disposition=Disposition.SETTLED_HEALTHY,
                      *, parent_inode=11, evidence=None, child_pid=202,
                      child_birth=(2345, 678901), collector_wait=None):
        f, fs, binding, io = self.committed_setup(disposition, parent_inode,
            child_pid=child_pid, child_birth=child_birth)
        if collector_wait is not None:
            from d16_runtime.held_writer_lane_proof import encode_payload
            waits = tuple(collector_wait if wait.identity.uid == 0 else wait
                          for wait in f.payload.original_waits)
            f.proof_bytes = encode_payload(replace(f.payload, original_waits=waits))
            f.marker = (b"D16-HELD-LANE " + f.nonce.encode() + b" "
                + hashlib.sha256(f.proof_bytes).hexdigest().encode() + b"\n")
        context = Context(binding.packet_sha256, binding.lane_nonce, ATTEMPT,
                          binding.boot, CASE_NONCE, disposition.value)
        artifacts = dict(lane_proof=f.proof_bytes, creation=b"creation fixture",
                         collector_evidence=b"collector fixture",
                         sampler_evidence=b"sampler fixture")
        artifacts.update(evidence or {})
        timeline = []
        def emit(raw):
            f.marker = raw
            return len(raw)
        publish(io, context, artifacts, emit_marker=emit)
        namespaces = tuple(io.namespaces.values())
        io = ArtifactIO(binding, namespaces, filesystem=fs, guard=f.guard)
        timeline.clear()
        original_publish = io.publish
        def record_publish(role, raw):
            timeline.append("artifact:" + role)
            return original_publish(role, raw)
        io.publish = record_publish
        native = f.native
        for name, method in (("native:audit", "persist_audit"),
                             ("native:unlink", "unlink_holder"),
                             ("native:rmdir", "remove_directory")):
            original = getattr(native, method)
            def wrapped(*args, _original=original, _name=name, **kwargs):
                timeline.append(_name)
                return _original(*args, **kwargs)
            setattr(native, method, wrapped)
        return f, fs, binding, io, timeline

    def test_real_adoption_precedes_native_audit_and_conditional_removal(self):
        for disposition in (Disposition.SETTLED_HEALTHY, Disposition.SETTLED_FAILED):
            with self.subTest(disposition=disposition):
                f, fs, binding, io, timeline = self.run_committed(disposition)
                events = []
                original_publish = io.publish
                def record_adoption(role, raw):
                    if role == "adoption":
                        events.append("adoption:durable")
                    return original_publish(role, raw)
                io.publish = record_adoption
                def authority(context, receipts, linked, observation):
                    events.append("authority:verified")
                    self.assertEqual(context.case_nonce, CASE_NONCE)
                    self.assertIs(observation.child_wait, f.child.original_wait)
                    return f.expected
                bridge = self.bridge(f, lambda *_: io, authority)
                try:
                    result = bridge(f.spec)
                    self.assertIsNotNone(result.proof, repr(result.raw.exception))
                    self.assertEqual(result.proof.code, disposition.value)
                    self.assertEqual(result.proof.result.release.disposition, disposition)
                    self.assertIs(result.raw.release, result.raw.original_audit.proof)
                    self.assertIs(result.raw.original_audit.child_wait,
                                  f.child.original_wait)
                    self.assertEqual(f.child.original_wait.raw_status, disposition.value << 8)
                    self.assertTrue(f.native.removed)
                    self.assertEqual(f.native.post_rmdir_state, "absent")
                    positions = [timeline.index("artifact:adoption"),
                                 timeline.index("native:audit"),
                                 timeline.index("native:unlink"),
                                 timeline.index("native:rmdir")]
                    self.assertEqual(positions, sorted(positions))
                    self.assertEqual(events, ["authority:verified", "adoption:durable"])
                    publication = result.proof.publication
                    self.assertEqual(publication.adoption_audit.reference.sha256,
                                     hashlib.sha256(publication.adoption_audit.raw).hexdigest())
                    self.assertTrue(publication.name_absent)
                finally:
                    f.close()

    def test_adoption_audit_short_write_keeps_common_lock_and_skips_native_audit(self):
        f, fs, _binding, io, _timeline = self.run_committed()
        def authority(_context, _receipts, _linked, _observation):
            fs.short_write = 0
            return f.expected
        try:
            result = self.bridge(f, lambda *_: io, authority)(f.spec)
            self.assertIsNone(result.proof)
            self.assertIsNotNone(result.raw.exception)
            self.assertIsNotNone(f.native.lock)
            self.assertFalse(f.native.audit_attempted)
            self.assertFalse(f.native.removed)
            self.assertEqual(result.raw.original_audit, None)
        finally:
            f.close()

    def test_private_binding_parent_mismatch_refuses_before_adoption(self):
        f, _fs, _binding, io, _timeline = self.run_committed(parent_inode=99)
        authority_calls = []
        try:
            result = self.bridge(f, lambda *_: io,
                                 lambda *_: authority_calls.append(True))(f.spec)
            self.assertIsNone(result.proof)
            self.assertEqual(result.raw.exception.args,
                             ("lane_owner_bridge_same_admitted_private_audit_parent",))
            self.assertIsNotNone(f.child.original_wait)
            self.assertIsNotNone(f.child.observation)
            self.assertEqual(authority_calls, [])
            self.assertEqual(io.used, set())
            self.assertIsNotNone(f.native.lock)
            self.assertFalse(f.native.audit_attempted)
            self.assertFalse(f.native.unlink_attempted)
            self.assertFalse(f.native.rmdir_attempted)
            self.assertFalse(f.native.removed)
        finally:
            f.close()

    def test_committed_artifact_provider_is_reached_only_after_original_wait_and_eofs(self):
        f = owner_tests.BridgeFixture()
        calls = []

        def provider(context, lock, child):
            calls.append((context, lock, child, f.child.original_wait,
                          f.child.observation))
            raise CustodyError("injected missing committed artifact")

        try:
            bridge = self.bridge(f, provider)
            result = bridge(f.spec)
            self.assertIsNone(result.proof)
            self.assertEqual(result.raw.diagnosis, "exception")
            self.assertEqual(len(calls), 1)
            self.assertIs(calls[0][1], f.native.lock)
            self.assertIs(calls[0][2], f.child.identity)
            self.assertIs(calls[0][3], f.child.original_wait)
            self.assertIs(calls[0][4].child_wait, f.child.original_wait)
            self.assertGreater(calls[0][4].stdout_eof_ns, 0)
            self.assertGreater(calls[0][4].stderr_eof_ns, 0)
            self.assertIsNotNone(f.native.lock)
            self.assertFalse(f.native.audit_attempted)
            self.assertFalse(f.native.removed)
        finally:
            f.close()

    def test_missing_stdout_eof_never_opens_committed_artifacts_or_audits(self):
        common = owner_tests.BridgeFixture(disposition=Disposition.SETTLED_HEALTHY)
        original_read = common.owner.read
        common.owner.read = lambda stream, size: (None if stream is common.owner.child.stdout
                                                  else original_read(stream, size))
        calls = []
        try:
            bridge = self.bridge(common,
                lambda *_: calls.append("artifact-open") or (_ for _ in ()).throw(
                    AssertionError("artifact provider called before EOF")))
            outcome = bridge(common.spec)
            self.assertIsNone(outcome.proof)
            self.assertEqual(calls, [])
            self.assertIsNotNone(common.child.refusal)
            self.assertIsNone(common.child.original_wait)
            self.assertFalse(common.native.audit_attempted)
            self.assertFalse(common.native.removed)
        finally:
            common.close()

    def test_attempt_pin_is_closed_and_legacy_authority_ports_are_rejected(self):
        f = owner_tests.BridgeFixture()
        try:
            with self.assertRaises(CustodyError):
                self.bridge(f, lambda *_: None, attempt="A" * 32)
            with self.assertRaises(CustodyError):
                CommittedLaneBridge(
                    spec=f.spec, context=f.context, guard=f.guard, outer=f.outer,
                    native=f.native, child=f.child, probe=f.probe, fixture=None,
                    now_ns=f.now, deadline_ns=f.bridge.deadline_ns,
                    sleep=f.bridge.sleep_port, clock_domain=f.bridge.clock_domain,
                    attempt=ATTEMPT, artifact_io_provider=lambda *_: None,
                    authenticate_artifacts=lambda *_: None,
                    expected_provider=lambda *_: None)
        finally:
            f.close()


if __name__ == "__main__":
    unittest.main()
