"""Injected foreground owner sequencing; no executable entry or system defaults.

Port implementations are trusted, separately inspected adapters. These typed
receipts classify their evidence; they do not authenticate caller-created data.
The module never spawns, authenticates, acquires a lock, or publishes by itself.
"""
from dataclasses import dataclass
from enum import Enum
import os

from .held_guardian import Guardian
from .held_guardian_receipts import Result as GuardianResult
from .held_writer_supervisor import Supervisor, Outcome as SupervisorOutcome
from .policy import CustodyError

_SUPERVISOR_RUN = Supervisor.run
_GUARDIAN_RUN = Guardian.run


class Classification(Enum):
    ACCEPTED = 'accepted'
    REFUSED = 'ordinary-refusal'
    UNKNOWN = 'unknown'


@dataclass(frozen=True)
class Context:
    """Captured admitted binding; preserve its original reference across ports."""
    binding: object


@dataclass(frozen=True)
class GateResult:
    context: Context
    classification: Classification
    evidence: object


@dataclass(frozen=True)
class OwnedStatus:
    """Original raw matching native wait and its authenticated retained receipt."""
    original: object
    raw_status: int
    receipt: object
    context: Context


@dataclass(frozen=True)
class AuthResult:
    context: Context
    classification: Classification
    status: OwnedStatus


@dataclass(frozen=True)
class CacheResult:
    context: Context
    classification: Classification
    status: OwnedStatus
    no_claim_effect: object = None  # Independent evidence, never a cyclic candidate.


@dataclass(frozen=True)
class Envelope:
    """Immutable encoded original-child binding; gates authenticate its bytes."""
    context: Context
    binding: bytes


@dataclass(frozen=True)
class InnerSpec:
    """Data only: never a callback or an in-process inner invocation.

    The lane adapter must check this envelope and directly spawn the original
    inner, preserving fd0 and independently collecting both EOFs and raw wait.
    """
    context: Context
    authentication: AuthResult
    envelope: Envelope


@dataclass(frozen=True)
class ClaimResult:
    context: Context
    classification: Classification
    original: object
    receipt: object


@dataclass(frozen=True)
class Initialized:
    context: Context
    claim: ClaimResult
    classification: Classification
    binding: object


@dataclass(frozen=True)
class ProofCandidate:
    context: Context
    result: object
    code: int
    evidence: object


@dataclass(frozen=True)
class ValidatedProof:
    context: Context
    result: object
    code: int
    verification: object


@dataclass(frozen=True)
class VerifiedProof:
    """Separate verifier's durable publication, bound to this exact raw result."""
    context: Context
    result: object
    code: int
    publication: object


@dataclass(frozen=True)
class LaneResult:
    context: Context
    raw: object
    proof: object = None


@dataclass(frozen=True)
class RoleBinding:
    """Inspected factory attests all nested effect ports use this same guard."""
    role: object
    guard: object


@dataclass(frozen=True)
class Outcome:
    kind: str
    raw: object = None
    code: object = None
    proof: object = None


@dataclass(frozen=True)
class Ports:
    """Every operation is explicit; no callback is called during construction.

    check(context), wrapper_gate(context), instructions(context),
    authenticate(context), inner_spec(context, auth), lane(spec),
    inner_gate(context, envelope), cache_check(context),
    cache_candidate(context, immutable_cache_result), claim(context),
    initialize(context, claim), supervisor_factory(context, initialized, guard),
    guardian_gate(context, envelope), guardian_factory(context, envelope, guard),
    proof_candidate(context, supervisor_result, initialized),
    verify_proof(context, raw_result, candidate, allowed_codes),
    publish_proof(context, raw_result, validated_proof).

    Gates positively verify original context, parent edge, pins and absence.
    Factories return RoleBinding of exactly inspected Supervisor/Guardian classes with
    guarded injected ports. lane is the one conditional lane composition and
    returns only after its separately verified original-child custody path.
    cache_candidate is called only for exact ordinary cache exit 1 and separate
    no-claim evidence. verify_proof must authenticate its closed documented
    stderr/status receipt and unchanged claim/effect absence, not infer expiry.
    verify_proof independently authenticates complete evidence. publish_proof
    durably publishes the inner proof and exact marker, or returns None. The
    conditional lane adapter independently verifies that publication before
    removal; wrapper never publishes after the lane returns.
    No callback may swallow a non-Exception interruption and issue new effects.
    """
    check: object
    wrapper_gate: object
    instructions: object
    authenticate: object
    inner_spec: object
    lane: object
    inner_gate: object
    cache_check: object
    cache_candidate: object
    claim: object
    initialize: object
    supervisor_factory: object
    guardian_gate: object
    guardian_factory: object
    proof_candidate: object
    verify_proof: object
    publish_proof: object


def _require(value, reason):
    if not value:
        raise CustodyError(reason)


def _owned_status(status, context):
    if not (type(status) is OwnedStatus and status.context is context
            and status.original is not None and status.receipt is not None
            and type(status.raw_status) is int and 0 <= status.raw_status <= 65535):
        return False
    raw = status.raw_status
    return ((raw & 255 == 0 and os.WIFEXITED(raw))
            or (raw & 65280 == 0 and os.WIFSIGNALED(raw)))


def _normal(status):
    return (type(status) is OwnedStatus
            and _owned_status(status, status.context)
            and status.raw_status & 255 == 0
            and os.WIFEXITED(status.raw_status))


def _envelope(value, context):
    return (type(value) is Envelope and value.context is context
            and type(value.binding) is bytes and 0 < len(value.binding) <= 65536)


class Handoff:
    """One invocation of one role; failure never dispatches cleanup or retry."""
    def __init__(self, ports, context):
        _require(type(ports) is Ports and type(context) is Context,
                 'typed owner ports and context')
        self.ports, self.context = ports, context
        self.used = False
        self.interruption = None
        self.pending_original = None
        self.refusal = None
        self.authentication = self.cache = self.claimed = self.initialized = None
        self.role = self.raw = self.proof = None
        self.lane_attempted = False
        self.validated_context = False

    def check_interruption(self):
        if self.interruption is not None:
            raise self.interruption

    def wrap(self, function):
        return lambda *args, **kwargs: self.call(function, *args, **kwargs)

    def call(self, function, *args, **kwargs):
        self.check_interruption()
        try:
            value = function(*args, **kwargs)
        except BaseException as exc:
            if self.interruption is None and not isinstance(exc, Exception):
                self.interruption = exc
                # No ordinary refusal or release classification survives this.
                self.refusal = None
                self.proof = None
            if self.interruption is not None:
                if exc is self.interruption:
                    raise
                raise self.interruption from None
            raise
        self.check_interruption()
        return value

    def _call(self, function, *args):
        return self.call(function, *args)

    def _start(self):
        if self.interruption is not None:
            raise self.interruption
        _require(not self.used, 'owner invocation already consumed')
        self.used = True

    def _gate(self, value):
        _require(type(value) is GateResult and value.context is self.context
                 and value.evidence is not None, 'original gate receipt')
        _require(value.classification is Classification.ACCEPTED,
                 'owner gate refused or unknown')
        self.validated_context = True

    def _status(self, value, expected):
        _require(self.validated_context and type(value) is expected
                 and value.context is self.context,
                 'original status context')
        # Retain malformed raw data in authentication/cache, but never classify
        # it as a real matching original native-status receipt.
        if _owned_status(value.status, self.context):
            self.pending_original = value.status
        _require(_normal(value.status) and value.status.context is self.context,
                 'pending, signalled or unknown original context')
        code = os.WEXITSTATUS(value.status.raw_status)
        _require((value.classification is Classification.ACCEPTED and code == 0)
                 or (value.classification is Classification.REFUSED and code != 0),
                 'status classification mismatch')
        self.pending_original = None
        return value.classification is Classification.ACCEPTED

    def _verified(self, raw, proof, allowed_codes):
        _require(type(proof) is VerifiedProof and proof.context is self.context
                 and proof.result is raw and type(proof.code) is int
                 and proof.code in allowed_codes and proof.publication is not None,
                 'separate verified publication required')
        self.proof = proof
        return Outcome('verified', raw, proof.code, proof)

    def _outcome(self, raw, candidate=None, allowed_codes=(80, 81)):
        self.raw = raw
        if candidate is None:
            return Outcome('preserved', raw)
        _require(type(candidate) is ProofCandidate
                 and candidate.context is self.context and candidate.result is raw
                 and type(candidate.code) is int and candidate.code in allowed_codes
                 and candidate.evidence is not None, 'typed proof candidate')
        validated = self._call(self.ports.verify_proof, self.context, raw,
                               candidate, allowed_codes)
        if validated is None:
            return Outcome('preserved', raw)
        _require(type(validated) is ValidatedProof
                 and validated.context is self.context and validated.result is raw
                 and type(validated.code) is int and validated.code == candidate.code
                 and validated.verification is not None, 'independent proof verification')
        proof = self._call(self.ports.publish_proof, self.context, raw, validated)
        if proof is None:
            return Outcome('preserved', raw)
        _require(type(proof) is VerifiedProof and proof.code == validated.code,
                 'published disposition mismatch')
        return self._verified(raw, proof, allowed_codes)

    def check(self):
        """Inert verification uses only its separate read-only port."""
        self._start()
        result = self._call(self.ports.check, self.context)
        self._gate(result)
        self.raw = result
        return Outcome('checked', result)

    def wrapper(self):
        self._start()
        self._gate(self._call(self.ports.wrapper_gate, self.context))
        self._call(self.ports.instructions, self.context)
        self.authentication = self._call(self.ports.authenticate, self.context)
        if not self._status(self.authentication, AuthResult):
            self.refusal = self.authentication
            return Outcome('pre-acquisition-refusal', self.authentication)
        spec = self._call(self.ports.inner_spec, self.context, self.authentication)
        _require(type(spec) is InnerSpec and spec.context is self.context
                 and spec.authentication is self.authentication
                 and _envelope(spec.envelope, self.context),
                 'closed original inner envelope')
        self.lane_attempted = True
        result = self._call(self.ports.lane, spec)
        _require(type(result) is LaneResult and result.context is self.context,
                 'typed conditional lane result')
        self.raw = result.raw
        if result.proof is None:
            return Outcome('preserved', result.raw)
        return self._verified(result.raw, result.proof, (80, 81, 82))

    def inner(self, envelope):
        self._start()
        _require(_envelope(envelope, self.context), 'data-only inner envelope')
        self._gate(self._call(self.ports.inner_gate, self.context, envelope))
        self.cache = self._call(self.ports.cache_check, self.context)
        if not self._status(self.cache, CacheResult):
            self.refusal = self.cache
            # Only a separate published full code-82 proof may return positively.
            if (os.WEXITSTATUS(self.cache.status.raw_status) != 1
                    or self.cache.no_claim_effect is None):
                return Outcome('preserved', self.cache)
            candidate = self._call(self.ports.cache_candidate, self.context, self.cache)
            result = self._outcome(self.cache, candidate, (82,))
            _require(result.code is None or result.code == 82,
                     'cache refusal requires code 82')
            return result
        self.claimed = self._call(self.ports.claim, self.context)
        _require(type(self.claimed) is ClaimResult
                 and self.claimed.context is self.context
                 and self.claimed.classification is Classification.ACCEPTED
                 and self.claimed.original is not None
                 and self.claimed.receipt is not None, 'exclusive durable claim')
        self.initialized = self._call(self.ports.initialize, self.context, self.claimed)
        _require(type(self.initialized) is Initialized
                 and self.initialized.context is self.context
                 and self.initialized.claim is self.claimed
                 and self.initialized.classification is Classification.ACCEPTED
                 and self.initialized.binding is not None, 'closed case initializer')
        binding = self._call(self.ports.supervisor_factory, self.context, self.initialized, self)
        _require(type(binding) is RoleBinding and binding.guard is self
                 and type(binding.role) is Supervisor
                 and 'run' not in vars(binding.role)
                 and Supervisor.run is _SUPERVISOR_RUN, 'inspected supervisor factory')
        self.role = binding.role
        self.raw = self._call(_SUPERVISOR_RUN, self.role)
        _require(type(self.raw) is SupervisorOutcome, 'exact supervisor outcome')
        # A consumed claim cannot become no-claim code 82, including an ordinary
        # supervisor pre-spawn refusal. Only independently settled effects qualify.
        codes = {'confirmed': 80, 'adverse_settled': 81}
        if self.raw.kind not in codes:
            return Outcome('preserved', self.raw)
        candidate = self._call(self.ports.proof_candidate, self.context,
                               self.raw, self.initialized)
        return self._outcome(self.raw, candidate, (codes[self.raw.kind],))

    def guardian(self, envelope):
        self._start()
        _require(_envelope(envelope, self.context), 'data-only guardian envelope')
        self._gate(self._call(self.ports.guardian_gate, self.context, envelope))
        binding = self._call(self.ports.guardian_factory, self.context, envelope, self)
        _require(type(binding) is RoleBinding and binding.guard is self
                 and type(binding.role) is Guardian
                 and 'run' not in vars(binding.role)
                 and Guardian.run is _GUARDIAN_RUN, 'inspected guardian factory')
        self.role = binding.role
        self.raw = self._call(_GUARDIAN_RUN, self.role)
        _require(type(self.raw) is GuardianResult, 'exact guardian result')
        return Outcome('guardian-observed', self.raw)
