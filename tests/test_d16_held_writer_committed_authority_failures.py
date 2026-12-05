"""Fail-closed authority callback and code-82 namespace regressions."""

import hashlib
import stat
import unittest
from dataclasses import replace

from d16_runtime.held_writer_committed_io import ArtifactIO, Namespace
from d16_runtime.held_writer_committed_transaction import Context, adopt
from d16_runtime.held_writer_evidence_commitment import (
    EvidenceCommitment, EvidenceReference, encode, marker)
from d16_runtime.held_writer_lane import Disposition
from d16_runtime.policy import CustodyError
from test_d16_held_writer_committed_artifacts import fixture, fresh_io, guard_for
from test_d16_held_writer_committed_release import committed_fixture, ATTEMPT, CLOCK


def refusal_fixture():
    fs, binding, _ = fixture()
    proof_fixture, proof_raw, _, _, observation = committed_fixture(
        Disposition.PRE_EFFECT_REFUSAL)
    roles = {"lane_proof": ("held-lane-proof.json", proof_raw),
             "pre_effect_evidence": ("held-pre-effect-evidence.json", b"cache-capture")}
    references = []
    for role, (leaf, raw) in roles.items():
        fd = fs.next_fd
        fs.next_fd += 1
        node = fs._node(1, fs.next_inode, data=raw, mode=0o600)
        fs.next_inode += 1
        fs.nodes[fd] = node
        fs.names[10][leaf] = fd
        fs.handles[fd] = fd
        references.append((role, EvidenceReference(1, node.st_ino, len(raw),
                                                    hashlib.sha256(raw).hexdigest())))
    value = EvidenceCommitment(binding.packet_sha256, proof_fixture.binding.nonce,
        ATTEMPT, proof_fixture.child.boot, None, 82, tuple(sorted(references)))
    expected_type = __import__("d16_runtime.held_writer_evidence_commitment",
                               fromlist=["ExpectedCommitment"]).ExpectedCommitment
    expected = expected_type(value.packet, value.lane_nonce, value.attempt, value.boot,
                             None, 82, value.references)
    committed = encode(value)
    fd = fs.next_fd
    fs.next_fd += 1
    node = fs._node(1, fs.next_inode, data=committed, mode=0o600)
    fs.nodes[fd] = node
    fs.names[10]["held-evidence-commitment.json"] = fd
    fs.handles[fd] = fd
    observation = replace(observation, stdout=marker(committed, expected))
    binding = replace(binding, lane_nonce=value.lane_nonce, boot=value.boot)
    io = ArtifactIO(binding, (Namespace("parent", 10, binding.parent_identity),),
                    filesystem=fs, guard=guard_for(binding))
    context = Context(value.packet, value.lane_nonce, ATTEMPT, value.boot, None, 82)
    return fs, io, context, proof_fixture, observation


class AuthorityFailureTests(unittest.TestCase):
    def test_marker_keyboard_interrupt_latches_handoff_without_followup_io(self):
        fs, binding, io = fixture(full=True)
        context = Context(binding.packet_sha256, binding.lane_nonce,
                          "f" * 32, binding.boot, "1" * 32, 80)
        artifacts = {role: (role + "\n").encode() for role in
            ("lane_proof", "creation", "collector_evidence", "sampler_evidence")}
        with self.assertRaises(KeyboardInterrupt):
            from d16_runtime.held_writer_committed_transaction import publish
            publish(io, context, artifacts,
                emit_marker=lambda _raw: (_ for _ in ()).throw(KeyboardInterrupt()))
        self.assertIsInstance(io.guard.interruption, KeyboardInterrupt)
        count = len(fs.events)
        with self.assertRaises(CustodyError):
            io.read("claim")
        self.assertEqual(len(fs.events), count)

    def test_authority_keyboard_interrupt_latches_and_blocks_later_filesystem_calls(self):
        fs, io, context, _, observation = refusal_fixture()

        def interrupt(*_args):
            raise KeyboardInterrupt("authority interrupted")

        with self.assertRaises(KeyboardInterrupt):
            adopt(io, context, observation, authenticate_artifacts=interrupt,
                  clock_domain=CLOCK)
        self.assertIsInstance(io.guard.interruption, KeyboardInterrupt)
        count = len(fs.events)
        with self.assertRaises(CustodyError):
            io.read("pre_effect_evidence")
        self.assertEqual(len(fs.events), count)

    def test_missing_or_contradictory_expected_proof_latches_before_retry(self):
        fs, io, context, _, observation = refusal_fixture()
        with self.assertRaises(CustodyError):
            adopt(io, context, observation,
                authenticate_artifacts=lambda *_args: None, clock_domain=CLOCK)
        count = len(fs.events)
        with self.assertRaises(CustodyError):
            io.read("lane_proof")
        self.assertEqual(len(fs.events), count)

    def test_tampered_marker_or_commitment_refuses_before_authority_and_io_retry(self):
        for tamper in ("marker", "commitment"):
            with self.subTest(tamper=tamper):
                fs, io, context, _, observation = refusal_fixture()
                if tamper == "marker":
                    observation = replace(observation,
                        stdout=observation.stdout[:-1] + bytes((observation.stdout[-1] ^ 1,)))
                else:
                    fd = fs.names[10]["held-evidence-commitment.json"]
                    node = fs.nodes[fd]
                    node.data = node.data[:-1] + bytes((node.data[-1] ^ 1,))
                called = []
                with self.assertRaises(CustodyError):
                    adopt(io, context, observation,
                        authenticate_artifacts=lambda *_args: called.append(True),
                        clock_domain=CLOCK)
                self.assertEqual(called, [])
                count = len(fs.events)
                with self.assertRaises(CustodyError):
                    io.read("pre_effect_evidence")
                self.assertEqual(len(fs.events), count)

        fs, io, context, proof_fixture, observation = refusal_fixture()
        contradictory = replace(proof_fixture.expected, expected_case_nonce="f" * 32)
        with self.assertRaises(CustodyError):
            adopt(io, context, observation,
                authenticate_artifacts=lambda *_args: contradictory, clock_domain=CLOCK)
        count = len(fs.events)
        with self.assertRaises(CustodyError):
            io.read("lane_proof")
        self.assertEqual(len(fs.events), count)

    def test_pre_effect_adoption_rejects_case_or_recorder_namespaces(self):
        fs, binding, _ = fixture(full=True)
        io = ArtifactIO(binding, (Namespace("parent", 10, binding.parent_identity),
                Namespace("case", 11, (1, 11, 503, stat.S_IFDIR | 0o700)),
                Namespace("recorder", 12, (1, 12, 503, stat.S_IFDIR | 0o700))),
                filesystem=fs, guard=guard_for(binding))
        proof_fixture, _, _, _, observation = committed_fixture(Disposition.PRE_EFFECT_REFUSAL)
        with self.assertRaises(CustodyError):
            adopt(io, Context(binding.packet_sha256, binding.lane_nonce, ATTEMPT,
                binding.boot, None, 82), observation,
                authenticate_artifacts=lambda *_args: proof_fixture.expected,
                clock_domain=CLOCK)
        self.assertEqual(fs.events.count("open"), 0)

    def test_settled_adoption_rejects_explicit_nonce_that_disagrees_with_reopened_marker(self):
        fs, binding, io = fixture(full=True)
        proof_fixture, _, _, _, observation = committed_fixture()
        # The fake fixed marker is 1*32 while the explicit caller value is 2*32.
        context = Context(binding.packet_sha256, binding.lane_nonce, ATTEMPT,
                          binding.boot, "2" * 32, 80)
        called = []
        with self.assertRaises(CustodyError):
            adopt(io, context, observation,
                authenticate_artifacts=lambda *_args: called.append(True)
                or proof_fixture.expected, clock_domain=CLOCK)
        self.assertEqual(called, [])
        count = len(fs.events)
        with self.assertRaises(CustodyError):
            io.read("claim")
        self.assertEqual(len(fs.events), count)

    def test_aliased_open_descriptor_is_rejected_without_closing_or_retrying(self):
        fs, binding, io = fixture(full=True, alias_open=True)
        with self.assertRaises(CustodyError):
            io.read("claim")
        self.assertEqual(fs.events.count("open"), 1)
        self.assertEqual(fs.events.count("close"), 0)
        count = len(fs.events)
        with self.assertRaises(CustodyError):
            io.read("claim")
        self.assertEqual(len(fs.events), count)


if __name__ == "__main__":
    unittest.main()
