"""Fake-only regressions for committed guardian semantic adoption."""

import stat
import unittest
from dataclasses import replace
from types import MappingProxyType, SimpleNamespace

from d16_runtime.held_writer_committed_io import ArtifactIO
from d16_runtime.held_writer_committed_transaction import Context
from d16_runtime.held_writer_committed_guardian import Authority
from d16_runtime.held_writer_inner_child import ChildObservation, InnerChild
from d16_runtime.held_writer_lane import OriginalWait, ProcessIdentity
from d16_runtime.held_writer_lane_proof import TransportObservation
from d16_runtime.held_writer_owner_session import KernelIdentity
from d16_runtime.policy import CustodyError
from test_d16_held_writer_committed_artifacts import fixture, guard_for
import test_d16_held_writer_host_connect as host_connect_tests


CLOCK = "fake-monotonic-v1"


def _receipt(io, role, raw):
    spec = io.specs[role]
    parent = io.namespaces[spec.scope].fd
    fs = io.filesystem
    fd = fs.next_fd
    fs.next_fd += 1
    node = fs._node(1, fs.next_inode, data=raw, mode=0o600)
    fs.next_inode += 1
    fs.names[parent][spec.leaf] = fd
    fs.nodes[fd] = node
    fs.handles[fd] = fd
    return io.read(role)


def _subject(io, *, raw_status=0):
    binding = io.binding
    guard = io.guard
    outer_pid, inner_pid = 410, 411
    identity = ProcessIdentity(inner_pid, 503, "42.000007", binding.boot)
    sample = ChildObservation(KernelIdentity(inner_pid, outer_pid, 503, 42, 7,
                                              binding.boot),
                              "/private/guardian", 410, 410, 0, 503)
    wait = OriginalWait(identity, raw_status)
    observation = TransportObservation(wait, b"marker\n", b"", 10, 11, 12, CLOCK)
    child = object.__new__(InnerChild)
    child.clock_domain = CLOCK
    child.observation = observation
    child.child_observation = sample
    child.identity = identity
    child.capture = SimpleNamespace(original=SimpleNamespace(pid=inner_pid))
    child.original_wait = wait
    child.context = SimpleNamespace(binding=binding)
    child.packet, child.nonce, child.boot = (binding.packet_sha256,
                                              binding.lane_nonce, binding.boot)
    child.guard = guard
    child.refusal = None
    child._started = child._waited = True
    child._identity = lambda value: identity if value is sample else None
    return child, observation, sample


def _receipts(io):
    # Fixed, unique fake leaves let the real ArtifactIO and RawReader enforce
    # descriptor, name, mode, EOF, and byte identity without a host filesystem.
    roles = ("claim", "creation", "guardian_transport", "collector_evidence",
             "sampler_evidence", "case_marker", "case_spec", "ready", "final",
             "retained")
    result = {}
    for role in roles:
        if role == "case_marker":
            raw = b"1" * 32
        else:
            raw = (role + "-bytes").encode("ascii")
        result[role] = _receipt(io, role, raw)
    return (tuple(result[name] for name in roles[:5]),
            tuple(result[name] for name in roles[5:]))


class CommittedGuardianAuthorityTests(unittest.TestCase):
    def _setup(self):
        fs, binding, _ = fixture()
        namespaces = ("parent",)
        # The guardian authority requires the exact admitted three-root mapping.
        from test_d16_held_writer_committed_artifacts import Namespace
        for fd, name in ((11, "case"), (12, "recorder")):
            fs.nodes[fd] = fs._node(1, fd, directory=True, mode=0o700)
            fs.names[fd] = {}
            fs.handles[fd] = fd
        fs.names[10][binding.case_name] = 11
        fs.names[10][binding.recorder_name] = 12
        for parent, leaf, raw in ((10, binding.case_name, b"case-dir"),
                (10, binding.recorder_name, b"recorder-dir"),
                (11, ".d16-case", b"1" * 32), (11, "spec.json", b"spec"),
                (11, "held-ready.json", b"ready"), (12, "held-final.json", b"final"),
                (12, "held-retained.json", b"retained"),
                (12, "held-guardian-transport.json", b"transport")):
            if leaf in (binding.case_name, binding.recorder_name):
                continue
            fd = fs.next_fd
            fs.next_fd += 1
            fs.nodes[fd] = fs._node(1, fd, data=raw, mode=0o600)
            fs.names[parent][leaf] = fd
            fs.handles[fd] = fd
        namespaces = (Namespace("parent", 10, binding.parent_identity),
            Namespace("case", 11, (1, 11, 503, stat.S_IFDIR | 0o700)),
            Namespace("recorder", 12, (1, 12, 503, stat.S_IFDIR | 0o700)))
        io = ArtifactIO(binding, namespaces, filesystem=fs, guard=guard_for(binding))
        return fs, io

    def test_direct_call_cannot_forge_authenticated_transaction_context(self):
        _fs, io = self._setup()
        child, observation, _sample = _subject(io)
        roles, linked = _receipts(io)
        authority = Authority(io, child, guardian_executable="/private/guardian",
                              clock_domain=CLOCK)
        with self.assertRaises(CustodyError):
            authority.verify(Context(io.binding.packet_sha256, io.binding.lane_nonce,
                "f" * 32, io.binding.boot, "1" * 32, 80), roles, linked, observation)
        # Direct calls must not manufacture the transaction's authenticated
        # callback context, even when the supplied values look well typed.
        self.assertIsNone(authority.reader)
        self.assertIn("authenticated", str(io.refusal).lower())

    def test_wrong_original_observation_refuses_before_artifact_reads(self):
        _fs, io = self._setup()
        child, observation, _sample = _subject(io)
        roles, linked = _receipts(io)
        authority = Authority(io, child, guardian_executable="/private/guardian",
                              clock_domain=CLOCK)
        changed = replace(observation, child_wait=replace(observation.child_wait,
                                                            raw_status=1 << 8))
        with self.assertRaises(CustodyError):
            authority.verify(Context(io.binding.packet_sha256, io.binding.lane_nonce,
                "f" * 32, io.binding.boot, "1" * 32, 80), roles, linked, changed)
        self.assertIsNone(authority.reader)

    def test_original_namespace_drift_and_wrong_context_are_refused(self):
        for mismatch in ("namespace", "context"):
            with self.subTest(mismatch=mismatch):
                _fs, io = self._setup()
                child, observation, _sample = _subject(io)
                roles, linked = _receipts(io)
                authority = Authority(io, child, guardian_executable="/private/guardian",
                                      clock_domain=CLOCK)
                context = Context(io.binding.packet_sha256, io.binding.lane_nonce,
                    "f" * 32, io.binding.boot, "1" * 32, 80)
                if mismatch == "namespace":
                    io.namespaces = MappingProxyType({**io.namespaces,
                        "recorder": replace(io.namespaces["recorder"], fd=11)})
                else:
                    context = replace(context, packet="e" * 64)
                with self.assertRaises(CustodyError):
                    authority.verify(context, roles, linked, observation)
                self.assertIsNone(authority.reader)

    def test_inner_child_type_is_required(self):
        _fs, io = self._setup()
        with self.assertRaises(CustodyError):
            Authority(io, object(), guardian_executable="/private/guardian",
                      clock_domain=CLOCK)

    def test_host_preserves_legacy_default_and_pins_opted_in_raw_roster_mode(self):
        host_tests = host_connect_tests.HostConnectTests()
        legacy = host_tests.make_host()
        strict = host_tests.make_host(require_raw_guardian_roster=True)
        self.assertFalse(legacy.require_raw_guardian_roster)
        self.assertTrue(strict.require_raw_guardian_roster)
        strict.require_raw_guardian_roster = False
        with self.assertRaises(CustodyError):
            strict.final_receipt(None, 0)


if __name__ == "__main__":
    unittest.main()
