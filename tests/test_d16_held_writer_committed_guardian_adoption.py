"""Synthetic end-to-end adoption through the real committed guardian reader."""

import hashlib
import json
import stat
import unittest
from dataclasses import FrozenInstanceError, replace
from types import SimpleNamespace
from unittest.mock import patch

from d16_runtime import held_writer_guardian_transport_codec as transport_codec
from d16_runtime import held_writer_committed_trace_observation as trace_observation
from d16_runtime.held_writer_guardian_chronology import verify_healthy_guardian_timing
from d16_runtime import held_writer_creation_enrollment_wire as enrollment_wire
from d16_runtime import held_writer_lane_proof as lane_proof
from d16_runtime.held_writer_committed_io import ArtifactIO, Namespace
from d16_runtime.held_writer_committed_transaction import Context, adopt
from d16_runtime.held_writer_committed_guardian import Authority, GuardianTiming
from d16_runtime.held_writer_evidence_commitment import (
    EvidenceCommitment, EvidenceReference, ExpectedCommitment, encode, marker)
from d16_runtime.held_writer_inner_child import ChildObservation, InnerChild
from d16_runtime.held_writer_lane import OriginalWait, ProcessIdentity
from d16_runtime.held_writer_lane_proof import TransportObservation
from d16_runtime.held_writer_owner_session import KernelIdentity, lane_process_identity
from d16_runtime.policy import CustodyError
from test_d16_held_writer_committed_artifacts import FakeFS, guard_for
from test_d16_held_writer_creation_enrollment_wire import _record_fixture, _wire
from test_d16_held_writer_final_evidence import Fixture as FinalFixture
from test_d16_held_guardian_native_composition import add_raw_roster
from test_d16_held_writer_lane_proof import Fixture as ProofFixture
import test_d16_held_writer_lane_proof as proof_fixture_module
import test_d16_held_writer_final_evidence as final_module


def _hash(raw):
    return hashlib.sha256(raw).hexdigest()


def _strict_transport(raw, expected, final_fixture, timestamps=None):
    times = dict(spawn_before_ns=90, spawn_after_ns=95, ready_ns=100,
        ready_received_ns=101, final_received_ns=102, stdout_eof_ns=103,
        stderr_eof_ns=103, wait_before_ns=104, wait_after_ns=105)
    if timestamps is not None:
        times.update(timestamps)
    document = transport_codec.decode(raw, expected=expected)
    ready = (b"D16-HELD-READY " + final_fixture.ready["case_nonce"].encode()
             + b" " + str(times["ready_ns"]).encode() + b" "
             + _hash(final_fixture.ready_bytes).encode() + b"\n")
    final = final_fixture.final_frame
    stdout = ready + final
    document["files"] = dict(ready_sha256=_hash(final_fixture.ready_bytes),
        final_sha256=_hash(final_fixture.final_bytes),
        retained_sha256=_hash(final_fixture.retained_bytes))
    if timestamps is not None:
        document["spawn"] = dict(before_ns=times["spawn_before_ns"],
                                 after_ns=times["spawn_after_ns"])
        document["wait"].update(before_ns=times["wait_before_ns"],
                                after_ns=times["wait_after_ns"])
    document["frames"] = dict(ready_ns=times["ready_ns"],
        ready_received_ns=times["ready_received_ns"],
        final_received_ns=times["final_received_ns"],
        ready_sha256=_hash(ready), final_sha256=_hash(final))
    document["streams"]["stdout"] = dict(bytes_hex=stdout.hex(), sha256=_hash(stdout),
        eof=True, eof_ns=times["stdout_eof_ns"])
    document["streams"]["stderr"] = dict(bytes_hex="", sha256=_hash(b""),
        eof=True, eof_ns=times["stderr_eof_ns"])
    return transport_codec.encode(document, expected=expected), ready, final, stdout


def _filesystem(binding, creation_receipt, record_raw, transport_raw, final_fixture,
                lane_raw, collector_raw=b"collector evidence"):
    fs = FakeFS()
    parent_identity = creation_receipt.parent_identity
    case_identity = creation_receipt.case_identity
    recorder_identity = creation_receipt.recorder_identity
    claim_identity = creation_receipt.claim_identity
    fs.nodes[10] = fs._node(parent_identity[0], parent_identity[1], directory=True, mode=0o700)
    for fd, identity in ((11, case_identity), (12, recorder_identity)):
        fs.nodes[fd] = fs._node(identity[0], identity[1], directory=True, mode=0o700)
        fs.names[fd] = {}
        fs.handles[fd] = fd
    fs.names[10][binding.case_name] = 11
    fs.names[10][binding.recorder_name] = 12
    files = ((10, binding.claim_name, creation_receipt.claim_bytes, claim_identity[1]),
        (10, "held-lane-proof.json", lane_raw, 200),
        (12, "held-creation-enrollment.json", record_raw, 201),
        (12, "held-guardian-transport.json", transport_raw, 202),
        (12, "held-collector-evidence.json", collector_raw, 203),
        (12, "held-sampler-evidence.json", b"sampler evidence", 204),
        (11, ".d16-case", final_fixture.ready["case_nonce"].encode(), 205),
        (11, "spec.json", creation_receipt.spec_bytes, 206),
        (11, "held-ready.json", final_fixture.ready_bytes, 207),
        (12, "held-final.json", final_fixture.final_bytes, 208),
        (12, "held-retained.json", final_fixture.retained_bytes, 209))
    for parent, leaf, data, inode in files:
        fd = fs.next_fd
        fs.next_fd += 1
        fs.nodes[fd] = fs._node(1, inode, data=data, mode=0o600)
        fs.names[parent][leaf] = fd
        fs.handles[fd] = fd
    fs.offsets = {}
    open_file = fs.open
    def open_compatible(name, flags, mode=0o777, *, dir_fd):
        return open_file(name, flags, mode, dir_fd=dir_fd)
    fs.open = open_compatible
    def read(fd, count):
        node = fs.nodes[fs.handles.get(fd, fd)]
        offset = fs.offsets.get(fd, 0)
        fs.offsets[fd] = offset + count
        return node.data[offset:offset + count]
    fs.read = read
    namespaces = (Namespace("parent", 10, parent_identity),
        Namespace("case", 11, case_identity), Namespace("recorder", 12, recorder_identity))
    io = ArtifactIO(binding, namespaces, filesystem=fs, guard=guard_for(binding))
    return fs, io


def _inner(binding, enrollment, marker_bytes, guard):
    identity = ProcessIdentity(enrollment.inner.pid, enrollment.inner.uid,
        f"{enrollment.inner.start_seconds}.{enrollment.inner.start_microseconds:06d}",
        enrollment.inner.boot)
    sample = ChildObservation(KernelIdentity(enrollment.inner.pid, enrollment.inner.parent,
        enrollment.inner.uid, enrollment.inner.start_seconds,
        enrollment.inner.start_microseconds, enrollment.inner.boot),
        enrollment.inner.executable, enrollment.inner.parent, enrollment.inner.parent,
        0, 503)
    wait = OriginalWait(identity, 80 << 8)
    observation = TransportObservation(wait, marker_bytes, b"", 10, 11, 12,
                                       enrollment.clock_domain)
    child = object.__new__(InnerChild)
    child.clock_domain = enrollment.clock_domain
    child.observation = observation
    child.child_observation = sample
    child.identity = identity
    child.capture = SimpleNamespace(original=SimpleNamespace(pid=identity.pid))
    child.original_wait = wait
    child.context = SimpleNamespace(binding=binding)
    child.packet, child.nonce, child.boot = (binding.packet_sha256,
        binding.lane_nonce, binding.boot)
    child.guard = guard
    child.refusal = None
    child._started = child._waited = True
    child._identity = lambda value: identity if value is sample else None
    return None, child


def _expected_proof(binding, enrollment, final_receipt, case_nonce):
    guardian = enrollment.guardian
    guardian_id = ProcessIdentity(guardian.pid, guardian.uid,
        f"{guardian.start_seconds}.{guardian.start_microseconds:06d}", guardian.boot)
    child = ProcessIdentity(enrollment.inner.pid, enrollment.inner.uid,
        f"{enrollment.inner.start_seconds}.{enrollment.inner.start_microseconds:06d}",
        enrollment.inner.boot)
    with patch.object(proof_fixture_module, "NONCE", binding.lane_nonce), \
         patch.object(proof_fixture_module, "CASE_NONCE", case_nonce):
        template = ProofFixture()
    collector = template.expected.collector_original
    collector_wait = replace(template.payload.original_waits[-1],
                              identity=collector)
    guardian_wait = replace(template.payload.original_waits[0], identity=guardian_id)
    payload = replace(template.payload, child=child,
                      original_waits=(guardian_wait, collector_wait))
    chain = replace(template.expected.collector_chain_original, parent=child.pid)
    expected = replace(template.expected, payload=payload,
        required_originals=(guardian_id, collector), guardian=final_receipt,
        guardian_original=guardian_id, expected_case_nonce=case_nonce,
        allowed_raw_statuses=((guardian_id, (0,)), (collector, (0,))),
        collector_chain_original=chain)
    return lane_proof.encode_payload(payload), expected


def _authenticator(authority, expected_proof, tamper, io, collector_trace):
    def authenticate(current, authority_roles, linked, observation):
        if tamper == "identity":
            authority.child.child_observation = replace(
                authority.child.child_observation,
                identity=replace(authority.child.child_observation.identity, pid=999))
        elif tamper == "namespace":
            from types import MappingProxyType
            io.namespaces = MappingProxyType({**io.namespaces,
                "recorder": replace(io.namespaces["recorder"], fd=11)})
        elif tamper == "context":
            authority.child.packet = "e" * 64
        if collector_trace is not None:
            binding = collector_trace["structural_pins"].binding
            context_fields = (current.packet, current.lane_nonce, current.attempt,
                              current.boot, current.case_nonce)
            bound_fields = (binding.packet, binding.lane_nonce, binding.attempt,
                            binding.boot, binding.case_nonce)
            if context_fields != bound_fields:
                raise AssertionError("adoption context differs from collector binding")
        guardian = authority.verify(current, authority_roles, linked, observation)
        if collector_trace is not None:
            receipt = next(r for r in authority_roles if r.role == "collector_evidence")
            trace = trace_observation.decode(receipt.raw,
                structural_pins=collector_trace["structural_pins"],
                replay_pins=collector_trace["replay_pins"])
            collector_trace["adopted_guardian"] = guardian
            collector_trace["adopted_trace"] = trace
            verify_healthy_guardian_timing(guardian, trace,
                replay_pins=collector_trace["replay_pins"])
        return expected_proof
    return authenticate


class CommittedGuardianAdoptionTests(unittest.TestCase):
    def build(self, *, include_roster=True, tamper=None, timestamps=None,
              collector_trace=None):
        (source, _projector, creation_receipt, _late, enrollment, record_raw,
         _creation_raw, transport_raw, compare_args, _host, _outcome) = _record_fixture()
        binding = source.binding
        nonce = creation_receipt.case_nonce
        case_path = binding.parent_path + "/" + binding.case_name
        with patch.multiple(final_module, NONCE=nonce, BOOT_ID=binding.boot,
                            BASE=case_path, OBSERVER_SHA=binding.observer_sha256):
            final_fixture = FinalFixture()
            if include_roster:
                add_raw_roster(final_fixture)
        transport_expected = enrollment_wire.compare(record_raw, **compare_args).expected
        transport_raw, _ready, _final, _stdout = _strict_transport(
            compare_args["guardian_raw"], transport_expected, final_fixture,
            timestamps=timestamps)
        record = json.loads(record_raw)
        record["enrollment"]["transport_sha256"] = _hash(transport_raw)
        record_raw = _wire(record)
        enrollment = replace(enrollment, transport_sha256=_hash(transport_raw))
        # Decode the strict final independently to produce the authority result
        # expected by the lane-proof composition.
        from d16_runtime.held_writer_final_evidence import decode_final_evidence
        final_receipt = decode_final_evidence(base=case_path, nonce=nonce, boot=binding.boot,
            observer_sha256=binding.observer_sha256, final_frame=final_fixture.final_frame,
            final_bytes=final_fixture.final_bytes, retained_bytes=final_fixture.retained_bytes,
            ready_bytes=final_fixture.ready_bytes,
            require_raw_guardian_roster=include_roster)
        proof_raw, expected_proof = _expected_proof(binding, enrollment, final_receipt, nonce)
        context = Context(binding.packet_sha256, binding.lane_nonce, creation_receipt.attempt,
                          binding.boot, nonce, 80)
        fs, io = _filesystem(binding, creation_receipt, record_raw, transport_raw,
                             final_fixture, proof_raw,
                             collector_raw=(collector_trace["raw"] if collector_trace
                                            else b"collector evidence"))
        role_names = ("lane_proof", "claim", "creation", "guardian_transport",
                      "collector_evidence", "sampler_evidence")
        references = []
        for name in role_names:
            spec = io.specs[name]
            parent = io.namespaces[spec.scope].fd
            fd = fs.names[parent][spec.leaf]
            node = fs.nodes[fd]
            references.append((name, EvidenceReference(node.st_dev, node.st_ino,
                len(node.data), _hash(node.data))))
        expected = ExpectedCommitment(binding.packet_sha256, binding.lane_nonce,
            context.attempt, binding.boot, nonce, 80,
            tuple(sorted(references)))
        commitment_raw = encode(EvidenceCommitment(expected.packet, expected.lane_nonce,
            expected.attempt, expected.boot, expected.case_nonce, expected.disposition,
            expected.references))
        commitment_fd = fs.next_fd
        fs.next_fd += 1
        fs.nodes[commitment_fd] = fs._node(1, 210, data=commitment_raw, mode=0o600)
        fs.names[10]["held-evidence-commitment.json"] = commitment_fd
        fs.handles[commitment_fd] = commitment_fd
        marker_bytes = marker(commitment_raw, expected)
        _fixture, child = _inner(binding, enrollment, marker_bytes, io.guard)
        authority = Authority(io, child, guardian_executable=enrollment.guardian_executable,
                              clock_domain=enrollment.clock_domain)
        authenticate = _authenticator(authority, expected_proof, tamper, io,
                                      collector_trace)
        return fs, io, context, child, authority, authenticate

    def test_real_adopt_authenticates_inner_then_two_open_raw_reader_and_strict_roster(self):
        fs, io, context, child, authority, authenticate = self.build()
        self.assertIsNone(authority.result)
        self.assertIsNone(authority.reader)
        result = adopt(io, context, child.observation,
            authenticate_artifacts=authenticate, clock_domain=child.clock_domain)
        self.assertEqual(result.release.release_proof.disposition.value, 80)
        self.assertEqual(len(authority.reader.reads), 2)
        self.assertEqual(authority.reader.reads[0]["raw"],
                         authority.reader.reads[1]["raw"])
        self.assertEqual(authority.reader.reads[0]["raw"],
                         next(r.raw for r in result.receipts
                              if r.role == "guardian_transport"))
        self.assertTrue(all(record["zero"] for record in authority.reader.reads))
        self.assertEqual(child.original_wait.raw_status, 80 << 8)

        receipt = next(r for r in result.receipts if r.role == "guardian_transport")
        source = transport_codec.decode(receipt.raw,
            expected=authority.result.enrollment.expected)
        timing = authority.result.timing
        self.assertIs(type(timing), GuardianTiming)
        self.assertEqual(timing, GuardianTiming(
            clock_domain=source["clock_domain"],
            spawn_before_ns=source["spawn"]["before_ns"],
            spawn_after_ns=source["spawn"]["after_ns"],
            ready_ns=source["frames"]["ready_ns"],
            ready_received_ns=source["frames"]["ready_received_ns"],
            final_received_ns=source["frames"]["final_received_ns"],
            stdout_eof_ns=source["streams"]["stdout"]["eof_ns"],
            stderr_eof_ns=source["streams"]["stderr"]["eof_ns"],
            wait_before_ns=source["wait"]["before_ns"],
            wait_after_ns=source["wait"]["after_ns"],
            faults=tuple(source["faults"])))
        with self.assertRaises(FrozenInstanceError):
            timing.ready_ns = 0

    def test_missing_guardian_raw_roster_refuses_adoption_and_preserves(self):
        _fs, io, context, child, authority, authenticate = self.build(include_roster=False)
        with self.assertRaises(CustodyError):
            adopt(io, context, child.observation,
                authenticate_artifacts=authenticate, clock_domain=child.clock_domain)
        self.assertIn("raw roster size", str(authority.refusal))
        self.assertEqual(len(authority.reader.reads), 2)
        self.assertIsNone(authority.result)

    def test_identity_namespace_and_child_context_drift_refuse_inside_auth_callback(self):
        expected = {"identity": "actual original inner identity",
                    "namespace": "unchanged original guardian roots",
                    "context": "original settled inner boundary"}
        for drift, reason in expected.items():
            with self.subTest(drift=drift):
                _fs, io, context, child, authority, authenticate = self.build(tamper=drift)
                with self.assertRaises(CustodyError):
                    adopt(io, context, child.observation,
                        authenticate_artifacts=authenticate, clock_domain=child.clock_domain)
                self.assertIn(reason, str(authority.refusal))
                self.assertIsNone(authority.result)
