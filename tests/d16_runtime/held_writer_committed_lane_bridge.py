"""Injected committed adoption through the existing conditional lane protocol.

No native provider, semantic authority, or executable selector is supplied here.
The artifact provider must independently open the already admitted namespaces;
semantic authority remains a mandatory, separately reviewed injected callback.
"""
import json
import hashlib
from dataclasses import dataclass

from .held_writer_committed_io import ArtifactIO, ArtifactReceipt
from .held_writer_committed_transaction import Context as AttemptContext, adopt
from .held_writer_lane import WrapperAudit
from .held_writer_lane_owner_bridge import SyntheticLaneBridge, _require
from .held_writer_lane_proof import ExpectedProof


@dataclass(frozen=True)
class CommittedPublication:
    """Both durable audits and the common lane's positive absent observation."""
    adoption_audit: ArtifactReceipt
    audit: WrapperAudit
    release: object
    name_absent: bool


class CommittedLaneBridge(SyntheticLaneBridge):
    """Reuse common lock, original-child custody, audit and conditional removal.

    artifact_io_provider(context, lock, child) returns a fresh independently
    reopened ArtifactIO using this exact Handoff and private Binding.
    authenticate_artifacts has transaction.adopt's mandatory callback signature.
    attempt is the wrapper's separately pinned 32-hex attempt, never marker data.
    All providers are fake/injected-only; none has a runtime default.
    """
    def __init__(self, *, attempt, artifact_io_provider, authenticate_artifacts,
                 **common):
        _require(type(attempt) is str and len(attempt) == 32
                 and all(c in '0123456789abcdef' for c in attempt), 'attempt_pin')
        _require(callable(artifact_io_provider) and callable(authenticate_artifacts),
                 'mandatory_committed_authority')
        _require('expected_provider' not in common and 'proof_reader' not in common,
                 'no_legacy_authority')
        common.setdefault('fixture', None)
        super().__init__(expected_provider=None, proof_reader=None, **common)
        self.attempt = attempt
        self.artifact_io_provider = artifact_io_provider
        self.authenticate_artifacts = authenticate_artifacts
        self.artifact_io = self.attempt_context = self.adoption = None
        self.adoption_audit = None

    def read_verified_proof(self, lock, child):
        observation = self.child.observation
        _require(lock is self.native.lock and lock is self.child.lock
                 and child is self.child.identity and self.child.refusal is None
                 and observation is not None
                 and observation.child_wait is self.child.original_wait,
                 'original_committed_observation')
        wait = observation.child_wait
        _require(wait.identity is child and type(wait.raw_status) is int
                 and wait.raw_status in (80 << 8, 81 << 8, 82 << 8),
                 'original_committed_disposition')
        _require(self.artifact_io is None and self.adoption is None,
                 'single_committed_adoption')
        self._retain_call(self.artifact_io_provider,
                          lambda value: setattr(self, 'artifact_io', value),
                          self.context, lock, child)
        io = self.artifact_io
        _require(type(io) is ArtifactIO and io.binding is self.context.binding
                 and io.guard is self.guard and io.refusal is None
                 and not io.used and not io.outstanding,
                 'original_private_artifact_io')
        b = io.binding
        private = self.native.private.identity
        _require(b.parent_identity[:2] == (private.device, private.inode),
                 'same_admitted_private_audit_parent')
        _require(b.packet_sha256 == lock.binding.packet == self.child.packet
                 and b.lane_nonce == lock.binding.nonce == self.child.nonce
                 and b.boot == child.boot == lock.binding.wrapper.boot,
                 'original_committed_binding')
        self.attempt_context = AttemptContext(
            b.packet_sha256, b.lane_nonce, self.attempt, b.boot, None,
            wait.raw_status >> 8)

        def authenticate(context, receipts, linked, observed):
            _require(observed is observation and observed.child_wait is wait,
                     'original_semantic_observation')
            proof = self.authenticate_artifacts(context, receipts, linked, observed)
            self.expected = proof
            _require(type(proof) is ExpectedProof
                     and proof.payload.binding == lock.binding
                     and proof.payload.child == child,
                     'committed_expected_binding')
            return proof

        self._retain_call(
            lambda: adopt(io, self.attempt_context, observation,
                          authenticate_artifacts=authenticate,
                          clock_domain=self.clock_domain),
            lambda value: setattr(self, 'adoption', value))
        self.release = self.adoption.release.release_proof
        self.proof_bytes = next(r.raw for r in self.adoption.receipts
                               if r.role == 'lane_proof')
        return self.release

    def persist_audit(self, audit):
        adoption, io = self.adoption, self.artifact_io
        _require(type(audit) is WrapperAudit and adoption is not None
                 and io is not None and io.refusal is None
                 and audit.proof is self.release
                 and self.release is adoption.release.release_proof
                 and audit.child_wait is self.child.original_wait
                 and adoption.observation is self.child.observation
                 and adoption.observation.child_wait is audit.child_wait
                 and self.native.lock is self.child.lock
                 and self.native.lock is not None
                 and audit.binding is self.native.lock.binding
                 and self.adoption_audit is None,
                 'original_committed_audit')
        observation = adoption.observation
        case = next((r.raw.decode('ascii') for r in adoption.receipts
                     if r.role == 'case_marker'), None)
        value = dict(
            schema='d16-held-evidence-adoption-v1', packet=self.child.packet,
            boot=self.attempt_context.boot, attempt=self.attempt,
            lane_nonce=self.child.nonce, case_nonce=case,
            disposition=self.release.disposition.value,
            commitment_sha256=adoption.release.commitment_digest,
            lane_proof_sha256=self.release.digest,
            original_inner=dict(pid=audit.child_wait.identity.pid,
                                uid=audit.child_wait.identity.uid,
                                start=audit.child_wait.identity.start,
                                boot=audit.child_wait.identity.boot,
                                raw_status=audit.child_wait.raw_status),
            stdout_eof_ns=observation.stdout_eof_ns,
            stderr_eof_ns=observation.stderr_eof_ns,
            reap_ns=observation.reap_ns, clock_domain=observation.clock_domain)
        raw = (json.dumps(value, sort_keys=True, separators=(',', ':'),
                          ensure_ascii=True, allow_nan=False) + '\n').encode('ascii')
        _require(0 < len(raw) <= 4096, 'bounded_adoption_audit')
        self._retain_call(lambda: io.publish('adoption', raw),
                          lambda value: setattr(self, 'adoption_audit', value))
        receipt = self.adoption_audit
        _require(type(receipt) is ArtifactReceipt and receipt.role == 'adoption'
                 and receipt.scope == 'parent'
                 and receipt.leaf == 'held-evidence-adoption.json'
                 and receipt.raw == raw and receipt.reference.size == len(raw)
                 and receipt.reference.sha256 == hashlib.sha256(raw).hexdigest()
                 and receipt.reference.device > 0 and receipt.reference.inode > 0
                 and io.refusal is None and not io.outstanding,
                 'durable_original_adoption_audit')
        # A durable adoption record alone cannot release the common lock.
        return super().persist_audit(audit)

    def _publication(self, outcome):
        if (type(self.adoption_audit) is not ArtifactReceipt
                or self.adoption_audit.role != 'adoption'
                or self.adoption_audit.scope != 'parent'
                or self.adoption_audit.leaf != 'held-evidence-adoption.json'
                or self.artifact_io is None
                or self.artifact_io.refusal is not None
                or self.artifact_io.outstanding):
            return None
        native = super()._publication(outcome)
        if native is None:
            return None
        return CommittedPublication(self.adoption_audit, native.audit,
                                    native.release, native.name_absent)
