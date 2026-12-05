"""Bound guardian semantic adoption; no launch, proof payload or wait provider.

The transaction authenticates the fixed artifact references before calling this
adapter. This adapter independently reopens the guardian transport and checks
the original inner observation plus all linked guardian evidence. It grants no
collector, sampler, lane disposition or process-cleanup authority.
"""
from dataclasses import dataclass
import hashlib
from types import MappingProxyType

from .held_writer_committed_io import ArtifactIO, ArtifactReceipt, Namespace
from .held_writer_committed_transaction import Context, verify_authenticated_handoff
from .held_writer_creation_wire import Reopened
from .held_writer_creation_enrollment_wire import compare, EnrollmentDerivedExpectation
from .held_writer_evidence_commitment import EvidenceReference
from .held_writer_creation_enrollment_wire import EnrollmentIdentity
from .held_writer_guardian_transport_reader import Binding, RawReader, RawReceipt
from .held_writer_guardian_transport_codec import decode
from .held_writer_final_evidence import decode_final_evidence
from .held_writer_inner_child import InnerChild, ChildObservation
from .held_writer_lane import OriginalWait, ProcessIdentity
from .held_writer_lane_proof import TransportObservation
from .held_writer_owner_session import KernelIdentity, lane_process_identity
from .held_writer_private_claim_verify import require
from .held_writer_supervisor import FinalReceipt
from .held_guardian_keeper import FINAL


@dataclass(frozen=True)
class GuardianTiming:
    """Original clock facts from the authenticated guardian transport."""
    clock_domain: str
    spawn_before_ns: int
    spawn_after_ns: int
    ready_ns: int
    ready_received_ns: int
    final_received_ns: int
    stdout_eof_ns: int
    stderr_eof_ns: int
    wait_before_ns: int
    wait_after_ns: int
    faults: tuple[str, ...]


@dataclass(frozen=True)
class GuardianAuthority:
    final_receipt: FinalReceipt
    original_wait: OriginalWait
    original: ProcessIdentity
    enrollment: EnrollmentDerivedExpectation
    timing: GuardianTiming


def _digest(raw):
    return hashlib.sha256(raw).hexdigest()


class Authority:
    """One-use bound authority over original wrapper state and admitted roots.

    Construct after the original inner wait. The admitted namespace mapping is
    an actual immutable mapping of frozen Namespace values, not a caller-owned
    dictionary facade. Receipt bytes alone cannot supply original identities.
    """
    def __init__(self, io, inner_child, *, guardian_executable, clock_domain):
        require(type(io) is ArtifactIO and type(inner_child) is InnerChild,
                'exact guardian authority owners')
        require(type(io.namespaces) is MappingProxyType
                and set(io.namespaces) == {'parent', 'case', 'recorder'}
                and all(type(n) is Namespace and type(n.identity) is tuple
                        for n in io.namespaces.values()), 'immutable admitted guardian roots')
        require(type(guardian_executable) is str and guardian_executable.startswith('/')
                and all(p not in ('', '.', '..') for p in guardian_executable[1:].split('/')),
                'admitted guardian executable')
        require(type(clock_domain) is str and clock_domain == inner_child.clock_domain,
                'original guardian clock')
        self.io, self.child = io, inner_child
        self.roots = tuple(sorted(io.namespaces.items()))
        self.namespaces = io.namespaces
        self.binding = io.binding
        self.observation = inner_child.observation
        self.child_observation = inner_child.child_observation
        self.guardian_executable, self.clock_domain = guardian_executable, clock_domain
        self.used = False
        self.refusal = self.result = self.reader = None

    def _original(self, observation, context):
        c, io = self.child, self.io
        require(io.binding is self.binding and io.namespaces is self.namespaces
                and tuple(sorted(io.namespaces.items())) == self.roots
                and io.refusal is None, 'unchanged original guardian roots')
        require(type(observation) is TransportObservation
                and observation is self.observation is c.observation
                and c.refusal is None and c._started is True and c._waited is True
                and c.guard is io.guard
                and c.context.binding is self.binding, 'actual retained inner transport')
        sample = c.child_observation
        require(type(sample) is ChildObservation and sample is self.child_observation
                and type(sample.identity) is KernelIdentity
                and c._identity(sample) == c.identity
                and observation.child_wait is c.original_wait
                and observation.child_wait.identity is c.identity,
                'actual original inner identity and wait')
        require(context.packet == c.packet == self.binding.packet_sha256
                and context.lane_nonce == c.nonce == self.binding.lane_nonce
                and context.boot == c.boot == self.binding.boot
                and observation.clock_domain == self.clock_domain
                and observation.child_wait.raw_status == context.disposition << 8
                and observation.stderr == b''
                and all(type(t) is int and 0 < t <= 2**63-1 for t in
                        (observation.stdout_eof_ns, observation.stderr_eof_ns, observation.reap_ns))
                and max(observation.stdout_eof_ns, observation.stderr_eof_ns) < observation.reap_ns,
                'original settled inner boundary')
        k = sample.identity
        return EnrollmentIdentity(k.pid, k.parent, k.uid, k.boot,
                                  k.start_seconds, k.start_microseconds, sample.executable)

    def _receipts(self, receipts, expected):
        require(type(receipts) is tuple and len(receipts) == len(expected)
                and all(type(r) is ArtifactReceipt for r in receipts)
                and {r.role for r in receipts} == set(expected), 'exact guardian receipt set')
        result = {r.role: r for r in receipts}
        for role, r in result.items():
            spec = self.io.specs[role]
            require(r.scope == spec.scope and r.leaf == spec.leaf
                    and role in self.io.used and type(r.raw) is bytes
                    and 0 < len(r.raw) <= spec.cap
                    and type(r.reference) is EvidenceReference
                    and all(type(v) is int and v > 0 for v in
                            (r.reference.device, r.reference.inode, r.reference.size))
                    and r.reference.size == len(r.raw) and r.reference.sha256 == _digest(r.raw),
                    'fixed authenticated guardian receipt')
        return result

    def verify(self, context, role_receipts, linked_receipts, observation):
        require(not self.used, 'guardian authority one-shot')
        self.used = True
        try:
            return self.io.checked(self._verify, context, role_receipts, linked_receipts, observation)
        except BaseException as exc:
            self.refusal = exc
            raise

    def _verify(self, context, role_receipts, linked_receipts, observation):
        verify_authenticated_handoff(self.io, context, role_receipts, linked_receipts, observation)
        require(type(context) is Context and context.disposition in (80, 81),
                'settled guardian context only')
        inner = self._original(observation, context)
        roles = self._receipts(role_receipts,
            ('claim', 'creation', 'guardian_transport', 'collector_evidence', 'sampler_evidence'))
        links = self._receipts(linked_receipts, ('case_marker', 'case_spec', 'ready', 'final', 'retained'))
        references = tuple(roles.values()) + tuple(links.values())
        require(len({(r.reference.device, r.reference.inode) for r in references}) == len(references),
                'nonaliased guardian artifact references')
        require(links['case_marker'].raw == context.case_nonce.encode('ascii'),
                'resolved original case nonce')
        ns, b = self.namespaces, self.binding
        read_binding = Binding(ns['parent'].fd, b.parent_path, ns['parent'].identity,
                               ns['recorder'].fd, b.recorder_name, ns['recorder'].identity)
        self.reader = RawReader(read_binding, filesystem=self.io.filesystem, guard=self.io.guard)
        raw = self.reader.read(read_binding)
        committed = roles['guardian_transport']
        require(type(raw) is RawReceipt and raw.raw == committed.raw
                and raw.sha256 == committed.reference.sha256
                and raw.file_identity == (committed.reference.device, committed.reference.inode, 503, 0o100600),
                'independent two-open guardian transport agreement')
        claim = roles['claim']
        reopened = Reopened(ns['parent'].identity,
            (claim.reference.device, claim.reference.inode, 503, 0o100600),
            ns['case'].identity, ns['recorder'].identity, claim.raw,
            links['case_spec'].raw, links['case_marker'].raw)
        enrollment = compare(roles['creation'].raw, binding=b, attempt=context.attempt,
            reopened=reopened, inner=inner, guardian_executable=self.guardian_executable,
            clock_domain=self.clock_domain, guardian_raw=raw.raw,
            guardian_reference_sha256=raw.sha256,
            guardian_recorder_identity=ns['recorder'].identity)
        return self._final(context, links, raw, enrollment)

    def _final(self, context, links, raw, enrollment):
        b = self.binding
        document = decode(raw.raw, expected=enrollment.expected)
        require(document['eligible'] is True, 'eligible original guardian transport')
        for name in ('ready', 'final', 'retained'):
            require(document['files'][name + '_sha256'] == _digest(links[name].raw),
                    'independently reopened guardian ' + name)
        stdout = bytes.fromhex(document['streams']['stdout']['bytes_hex'])
        frames = [line + b'\n' for line in stdout.split(b'\n')[:-1]
                  if FINAL.fullmatch(line + b'\n')]
        require(len(frames) == 1, 'actual captured original FINAL')
        final = decode_final_evidence(base=b.parent_path + '/' + b.case_name,
            nonce=context.case_nonce, boot=b.boot, observer_sha256=b.observer_sha256,
            final_frame=frames[0], final_bytes=links['final'].raw,
            retained_bytes=links['retained'].raw, ready_bytes=links['ready'].raw,
            require_raw_guardian_roster=True)
        g = enrollment.enrollment.guardian
        original = lane_process_identity(KernelIdentity(g.pid, g.parent, g.uid,
            g.start_seconds, g.start_microseconds, g.boot))
        status = 0 if final.qualification_candidate else 76 << 8
        require(document['wait']['pid'] == original.pid
                and document['wait']['raw_status'] == status
                and (context.disposition != 80 or final.qualification_candidate is True),
                'original guardian final raw status agreement')
        timing = GuardianTiming(
            document['clock_domain'],
            document['spawn']['before_ns'], document['spawn']['after_ns'],
            document['frames']['ready_ns'], document['frames']['ready_received_ns'],
            document['frames']['final_received_ns'],
            document['streams']['stdout']['eof_ns'], document['streams']['stderr']['eof_ns'],
            document['wait']['before_ns'], document['wait']['after_ns'],
            tuple(document['faults']))
        self.result = GuardianAuthority(
            final, OriginalWait(original, status), original, enrollment, timing)
        return self.result
