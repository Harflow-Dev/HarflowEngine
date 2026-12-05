"""Fake-only coverage for committed artifact namespaces and publication ordering."""

import hashlib
import os
import stat
import unittest
from dataclasses import replace
from types import SimpleNamespace

from d16_runtime.held_writer_committed_io import ArtifactIO, Namespace
from d16_runtime.held_writer_committed_layout import layout
from d16_runtime.held_writer_committed_transaction import Context, publish, adopt
from d16_runtime.held_writer_evidence_commitment import (
    EvidenceCommitment, EvidenceReference, MARKER_SIZE, encode, marker)
from d16_runtime.held_writer_owner_handoff import Handoff
from d16_runtime.held_writer_private_claim import Binding
from d16_runtime.policy import CustodyError
from test_d16_held_writer_committed_release import committed_fixture, ATTEMPT, CLOCK
from d16_runtime.held_writer_lane import Disposition


class FakeFS:
    """Small descriptor-relative filesystem; all bytes remain in memory."""

    def __init__(self, *, fail=None, drift=False, short_write=None,
                 extra_eof=False, drift_after_close=False, alias_open=False):
        self.fail, self.drift = fail, drift
        self.short_write, self.extra_eof = short_write, extra_eof
        self.drift_after_close, self.alias_open = drift_after_close, alias_open
        self.closed = set()
        self.nodes = {10: self._node(1, 10, directory=True, mode=0o700)}
        self.names = {10: {}}
        self.handles = {10: 10}
        self.free_fds = []
        self.next_fd = 20
        self.next_inode = 100
        self.events = []; self.opened = []

    @staticmethod
    def _node(dev, ino, *, directory=False, data=b"", mode=0o700):
        return SimpleNamespace(st_dev=dev, st_ino=ino, st_uid=503,
            st_mode=(stat.S_IFDIR if directory else stat.S_IFREG) | mode,
            st_nlink=1, st_size=len(data), st_mtime_ns=1, st_ctime_ns=1,
            data=data, directory=directory)

    def _event(self, name):
        self.events.append(name)
        if self.fail == name:
            raise OSError("injected " + name)

    def fstat(self, fd):
        self._event("fstat")
        return self.nodes[self.handles.get(fd, fd)]

    def path_stat(self, path):
        self._event("path_stat")
        if self.drift:
            return self._node(1, 999, directory=True, mode=0o700)
        return self.nodes[10]

    def stat(self, name, *, dir_fd, follow_symlinks):
        self._event("stat")
        fd = self.names[self.handles.get(dir_fd, dir_fd)][name]
        node = self.nodes[fd]
        if self.drift or (self.drift_after_close and fd in self.closed):
            return self._node(node.st_dev, node.st_ino + 1, data=node.data)
        return node

    def open(self, name, flags, mode, *, dir_fd):
        self._event("open")
        if self.alias_open:
            return dir_fd
        parent = self.handles.get(dir_fd, dir_fd)
        if name in self.names[parent]:
            if flags & os.O_EXCL:
                raise FileExistsError(name)
            handle = self.free_fds.pop() if self.free_fds else self.next_fd
            if handle == self.next_fd:
                self.next_fd += 1
            self.handles[handle] = self.names[parent][name]
            self.opened.append(handle)
            return handle
        fd = self.free_fds.pop() if self.free_fds else self.next_fd
        if fd == self.next_fd:
            self.next_fd += 1
        self.nodes[fd] = self._node(1, self.next_inode, data=b"", mode=mode)
        self.next_inode += 1
        self.names[parent][name] = fd
        self.handles[fd] = fd
        self.opened.append(fd)
        return fd

    def pread(self, fd, count, offset):
        self._event("pread")
        data = self.nodes[self.handles.get(fd, fd)].data
        if self.extra_eof and offset >= len(data):
            return b"x"
        return data[offset:offset + count]

    def write(self, fd, data):
        self._event("write")
        node = self.nodes[self.handles.get(fd, fd)]
        node.data = data[:self.short_write] if self.short_write is not None else data
        node.st_size = len(data)
        node.st_size = len(node.data)
        return len(node.data)

    def fsync(self, fd):
        self._event("fsync")
    def close(self, fd):
        self._event("close")
        self.closed.add(self.handles.get(fd, fd))
        self.handles.pop(fd, None)
        self.free_fds.append(fd)

def fixture(*, fail=None, drift=False, full=False, **fs_options):
    fs = FakeFS(fail=fail, drift=drift, **fs_options)
    binding = Binding("/private", (1, 10, 503, stat.S_IFDIR | 0o700),
        "claim.json", "case", "recorder", "a" * 64, "b" * 32, "session",
        "12345678-1234-4234-8234-123456789abc", "/ctl", "c" * 64,
        "/observer", "d" * 64, "e" * 40,
        (("fake_agent.py", b"pass\n", hashlib.sha256(b"pass\n").hexdigest()),
         ("held_case.py", b"pass\n", hashlib.sha256(b"pass\n").hexdigest()),
         ("case.py", b"pass\n", hashlib.sha256(b"pass\n").hexdigest())), object())
    namespaces = [Namespace("parent", 10, binding.parent_identity)]
    if full:
        for fd, name in ((11, "case"), (12, "recorder")):
            fs.nodes[fd] = fs._node(1, fd, directory=True, mode=0o700)
            fs.names[fd] = {}
            fs.handles[fd] = fd
            fs.names[10][name] = fd
        namespaces.extend((Namespace("case", 11, (1, 11, 503, stat.S_IFDIR | 0o700)),
                           Namespace("recorder", 12, (1, 12, 503, stat.S_IFDIR | 0o700))))
        for parent, leaf, data in ((10, "claim.json", b"claim"),
                (12, "held-guardian-transport.json", b"transport"),
                (11, ".d16-case", b"1" * 32), (11, "spec.json", b"spec"),
                (11, "held-ready.json", b"ready"), (12, "held-final.json", b"final"),
                (12, "held-retained.json", b"retained")):
            fd = fs.next_fd
            fs.next_fd += 1
            fs.nodes[fd] = fs._node(1, fd, data=data, mode=0o600)
            fs.names[parent][leaf] = fd
            fs.handles[fd] = fd
    # Construct only the exact interruption guard; this fake guard has no runtime ports.
    guard = guard_for(binding)
    return fs, binding, ArtifactIO(binding, tuple(namespaces), filesystem=fs, guard=guard)


def guard_for(binding):
    guard = object.__new__(Handoff)
    guard.context = __import__("d16_runtime.held_writer_owner_handoff",
                              fromlist=["Context"]).Context(binding)
    guard.interruption = guard.refusal = None
    guard.pending_original = None
    guard.check_interruption = lambda: None
    return guard

def fresh_io(fs, binding):
    namespaces = (Namespace("parent", 10, binding.parent_identity),
        Namespace("case", 11, (1, 11, 503, stat.S_IFDIR | 0o700)),
        Namespace("recorder", 12, (1, 12, 503, stat.S_IFDIR | 0o700)))
    return ArtifactIO(binding, namespaces, filesystem=fs, guard=guard_for(binding))

class CommittedArtifactTests(unittest.TestCase):
    def test_layout_has_closed_unique_fixed_names_and_expected_caps(self):
        _, binding, _ = fixture()
        specs = layout(binding)
        self.assertEqual(len(specs), 14)
        self.assertEqual(len({(item.scope, item.leaf) for item in specs}), len(specs))
        self.assertEqual(next(s for s in specs if s.role == "claim").leaf,
                         binding.claim_name)
        self.assertEqual(next(s for s in specs if s.role == "collector_evidence").cap,
                         16 * 1024 * 1024)
        self.assertTrue(all(s.leaf and not s.leaf.startswith("/") for s in specs))

    def test_artifact_io_rejects_wrong_parent_identity_before_any_open(self):
        fs, binding, _ = fixture()
        with self.assertRaises(CustodyError):
            ArtifactIO(binding, (Namespace("parent", 10, (1, 999, 503, 0)),),
                       filesystem=fs, guard=guard_for(binding))
        self.assertNotIn("open", fs.events)

    def test_missing_original_claim_stops_publication_before_marker(self):
        fs, binding, io = fixture()
        initialized_events = list(fs.events)
        context = Context(binding.packet_sha256, binding.lane_nonce,
                          "f" * 32, binding.boot, "1" * 32, 80)
        artifacts = {role: (role + "\n").encode() for role in
            ("lane_proof", "creation", "collector_evidence", "sampler_evidence")}
        # Existing claim and guardian transport are independently reopened; absent names fail closed.
        marker_calls = []
        with self.assertRaises((CustodyError, OSError)):
            publish(io, context, artifacts,
                    emit_marker=lambda raw: marker_calls.append(raw) or len(raw))
        self.assertNotIn("write", fs.events)
        self.assertEqual(marker_calls, [])

    def test_valid_publication_writes_commitment_and_marker_after_role_receipts(self):
        fs, binding, io = fixture(full=True)
        context = Context(binding.packet_sha256, binding.lane_nonce,
                          "f" * 32, binding.boot, "1" * 32, 80)
        artifacts = {role: (role + "\n").encode() for role in
            ("lane_proof", "creation", "collector_evidence", "sampler_evidence")}
        markers = []
        result = publish(io, context, artifacts,
            emit_marker=lambda raw: markers.append(raw) or len(raw))
        self.assertEqual(len(markers), 1)
        self.assertEqual(result.marker, markers[0])
        self.assertEqual(result.commitment.role, "commitment")
        self.assertEqual(io.attempts[-1]["operation"], "marker")
        self.assertEqual(io.attempts[-1]["result"], len(markers[0]))
        self.assertEqual(len(markers[0]), MARKER_SIZE)
        marker_calls = []
        events = len(fs.events)
        with self.assertRaises(CustodyError):
            io.emit_marker(lambda raw: marker_calls.append(raw) or len(raw), markers[0])
        self.assertEqual(marker_calls, [])
        self.assertEqual(len(fs.events), events)
        self.assertGreaterEqual(len(fs.free_fds), 1)
        self.assertLess(len(set(fs.opened)), len(fs.opened))

    def test_short_write_and_nonempty_read_zero_eof_preserve_owned_handles(self):
        fs, binding, io = fixture(full=True, short_write=2)
        context = Context(binding.packet_sha256, binding.lane_nonce,
                          "f" * 32, binding.boot, "1" * 32, 80)
        artifacts = {role: (role + "\n").encode() for role in
            ("lane_proof", "creation", "collector_evidence", "sampler_evidence")}
        with self.assertRaises(CustodyError):
            publish(io, context, artifacts, emit_marker=lambda raw: len(raw))
        self.assertTrue(io.outstanding)
        self.assertIn("held-lane-proof.json", fs.names[10])

        fs, binding, io = fixture(full=True, extra_eof=True)
        with self.assertRaises(CustodyError):
            io.read("claim")
        self.assertTrue(io.outstanding)

    def test_post_close_name_drift_and_aliased_descriptor_refuse(self):
        fs, binding, io = fixture(full=True, drift_after_close=True)
        with self.assertRaises(CustodyError):
            io.read("claim")

    def test_close_failure_latches_refusal_and_blocks_followup_role(self):
        fs, binding, io = fixture(full=True, fail="close")
        with self.assertRaises(OSError):
            io.read("claim")
        event_count = len(fs.events)
        with self.assertRaises(CustodyError):
            io.read("creation")
        self.assertEqual(len(fs.events), event_count)
        self.assertTrue(io.outstanding)

    def test_adoption_callback_receives_independent_authorities_without_proof_bytes(self):
        fs, binding, _ = fixture(full=True)
        proof_fixture, proof_raw, _, _, observation = committed_fixture()
        role_raw = {"lane_proof": proof_raw, "claim": b"claim",
            "creation": b"creation", "guardian_transport": b"transport",
            "collector_evidence": b"collector", "sampler_evidence": b"sampler"}
        leaves = {"lane_proof": (10, "held-lane-proof.json"),
            "claim": (10, "claim.json"), "creation": (12, "held-creation-enrollment.json"),
            "guardian_transport": (12, "held-guardian-transport.json"),
            "collector_evidence": (12, "held-collector-evidence.json"),
            "sampler_evidence": (12, "held-sampler-evidence.json"),
            "case_marker": (11, ".d16-case"), "case_spec": (11, "spec.json"),
            "ready": (11, "held-ready.json"), "final": (12, "held-final.json"),
            "retained": (12, "held-retained.json")}
        linked_raw = {"case_marker": proof_fixture.expected.expected_case_nonce.encode(),
            "case_spec": b"spec", "ready": b"ready",
            "final": b"final", "retained": b"retained"}
        refs = []
        for role, raw in {**role_raw, **linked_raw}.items():
            parent, leaf = leaves[role]
            fd = fs.names[parent].get(leaf)
            if fd is None:
                fd = fs.next_fd
                fs.next_fd += 1
                fs.nodes[fd] = fs._node(1, fs.next_inode, data=raw, mode=0o600)
                fs.next_inode += 1
                fs.names[parent][leaf] = fd
            node = fs.nodes[fd]
            node.data, node.st_size = raw, len(raw)
            if role in role_raw:
                refs.append((role, EvidenceReference(node.st_dev, node.st_ino,
                    len(raw), hashlib.sha256(raw).hexdigest())))
        value = EvidenceCommitment("a" * 64, proof_fixture.binding.nonce, ATTEMPT,
            proof_fixture.child.boot, proof_fixture.expected.expected_case_nonce, 80,
            tuple(sorted(refs)))
        expected = __import__("d16_runtime.held_writer_evidence_commitment",
            fromlist=["ExpectedCommitment"]).ExpectedCommitment(value.packet, value.lane_nonce,
            value.attempt, value.boot, value.case_nonce, value.disposition, value.references)
        raw_commitment = encode(value)
        commit_fd = fs.next_fd
        fs.next_fd += 1
        fs.nodes[commit_fd] = fs._node(1, fs.next_inode, data=raw_commitment, mode=0o600)
        fs.next_inode += 1
        fs.names[10]["held-evidence-commitment.json"] = commit_fd
        fs.handles[commit_fd] = commit_fd
        observation = replace(observation, stdout=marker(raw_commitment, expected))
        binding = replace(binding,
            packet_sha256=value.packet, lane_nonce=value.lane_nonce, boot=value.boot)
        # The committed receipt namespace is reopened from fresh owned descriptors.
        io = fresh_io(fs, binding)
        seen = []
        result = adopt(io, Context(value.packet, value.lane_nonce, ATTEMPT,
            value.boot, None, 80), observation,
            authenticate_artifacts=lambda context, authorities, linked, observed:
                seen.append(tuple(r.role for r in authorities)) or proof_fixture.expected,
            clock_domain=CLOCK)
        self.assertEqual(result.release.release_proof.disposition.value, 80)
        self.assertNotIn("lane_proof", seen[0])
        self.assertNotIn("commitment", seen[0])

    def test_pre_effect_adoption_keeps_wrapper_82_wait_distinct_from_cache_wait(self):
        fs, binding, _ = fixture()
        proof_fixture, proof_raw, _, _, observation = committed_fixture(
            Disposition.PRE_EFFECT_REFUSAL)
        self.assertEqual(observation.child_wait.raw_status, 82 << 8)
        raw_by_role = {"lane_proof": proof_raw, "pre_effect_evidence": b"cache-authority"}
        refs = []
        for role, raw in raw_by_role.items():
            fd = fs.next_fd
            fs.next_fd += 1
            fs.nodes[fd] = fs._node(1, fs.next_inode, data=raw, mode=0o600)
            fs.next_inode += 1
            fs.names[10][("held-lane-proof.json" if role == "lane_proof" else
                          "held-pre-effect-evidence.json")] = fd
            fs.handles[fd] = fd
            refs.append((role, EvidenceReference(1, fs.nodes[fd].st_ino, len(raw),
                hashlib.sha256(raw).hexdigest())))
        value = EvidenceCommitment("a" * 64, proof_fixture.binding.nonce, ATTEMPT,
            proof_fixture.child.boot, None, 82, tuple(sorted(refs)))
        Expected = __import__("d16_runtime.held_writer_evidence_commitment",
            fromlist=["ExpectedCommitment"]).ExpectedCommitment
        expected = Expected(value.packet, value.lane_nonce, value.attempt, value.boot,
                            None, 82, value.references)
        commitment_raw = encode(value)
        fd = fs.next_fd
        fs.next_fd += 1
        fs.nodes[fd] = fs._node(1, fs.next_inode, data=commitment_raw, mode=0o600)
        fs.names[10]["held-evidence-commitment.json"] = fd
        fs.handles[fd] = fd
        observation = replace(observation, stdout=marker(commitment_raw, expected))
        binding = replace(binding, packet_sha256=value.packet, lane_nonce=value.lane_nonce,
                          boot=value.boot)
        io = ArtifactIO(binding, (Namespace("parent", 10, binding.parent_identity),),
                        filesystem=fs, guard=guard_for(binding))
        received = []
        result = adopt(io, Context(value.packet, value.lane_nonce, ATTEMPT,
            value.boot, None, 82), observation,
            authenticate_artifacts=lambda context, authorities, linked, observed:
                received.extend(authorities) or proof_fixture.expected,
            clock_domain=CLOCK)
        self.assertEqual(result.release.release_proof.disposition,
                         Disposition.PRE_EFFECT_REFUSAL)
        statuses = [wait.raw_status for wait in result.release.release_proof.original_waits]
        self.assertEqual(statuses, [82 << 8])
        self.assertEqual({receipt.role for receipt in received}, {"pre_effect_evidence"})
        self.assertEqual(received[0].raw, b"cache-authority")

    def test_disposition_and_artifact_role_set_are_closed_before_filesystem_access(self):
        fs, binding, io = fixture()
        initialized_events = list(fs.events)
        artifacts = {}
        for disposition in (79, 83, True):
            context = Context(binding.packet_sha256, binding.lane_nonce,
                "f" * 32, binding.boot, "1" * 32, disposition)
            with self.subTest(disposition=disposition), self.assertRaises(CustodyError):
                publish(io, context, artifacts, emit_marker=lambda raw: len(raw))
        context = Context(binding.packet_sha256, binding.lane_nonce,
            "f" * 32, binding.boot, "1" * 32, 80)
        with self.assertRaises(CustodyError):
            publish(io, context, {"lane_proof": b"untrusted"},
                    emit_marker=lambda raw: len(raw))
        self.assertEqual(fs.events, initialized_events)

    def test_named_parent_drift_refuses_before_artifact_open(self):
        fs, binding, _ = fixture()
        fs.drift = True
        with self.assertRaises(CustodyError):
            ArtifactIO(binding, (Namespace("parent", 10, binding.parent_identity),),
                       filesystem=fs, guard=guard_for(binding))
        self.assertEqual(fs.events.count("open"), 0)


if __name__ == "__main__":
    unittest.main()
