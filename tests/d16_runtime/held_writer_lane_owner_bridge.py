"""Synthetic-only conditional lane composition; no effect providers or defaults.

Injected providers are trusted fixtures. Nested filesystem/probe callbacks must
use the same interruption guard and retain originals before post-effect checks;
this adapter does not authenticate callbacks or enable a live proof authority.
"""
from dataclasses import dataclass

from .held_writer_inner_child import InnerChild
from .held_writer_lane import (Outcome, Probe, WrapperAudit, _hex, _identity,
                               run_lane)
from .held_writer_lane_probe import ProbeReceipt, StrictBuildProbe
from .held_writer_lane_proof import ExpectedProof, compose_release
from .held_writer_native_lane import NativeLanePorts, RemovalUncertain
from .held_writer_owner_handoff import (Context, Handoff, InnerSpec, LaneResult,
                                        VerifiedProof)
from .held_writer_owner_session import OwnerSample, lane_process_identity
from .policy import CustodyError


class BridgeExpired(CustodyError):
    """The enclosing routine busy-wait budget cannot admit another effect."""


@dataclass(frozen=True)
class RawOutcome:
    outcome: object
    exception: object
    diagnosis: str
    native: object
    child: object
    probe: object
    probe_receipt: object
    original_audit: object
    release: object
    expected: object
    proof_bytes: object
    expiry: object
    first_refusal: object


@dataclass(frozen=True)
class SyntheticPublication:
    """In-memory corroboration only, not durable post-removal runtime proof."""
    audit: WrapperAudit
    release: object
    name_absent: bool


def _require(value, reason):
    if not value:
        raise CustodyError('lane_owner_bridge_' + reason)


class SyntheticLaneBridge:
    """One enrolled invocation, preserving exact injected objects on failure.

    expected_provider(context, lock, fixture, issued_identity) returns separately
    trusted ExpectedProof before proof_reader sees any published proof bytes.
    proof_reader(context, lock, issued_identity) independently reads the file.
    Both are synthetic fixture ports; neither has a runtime default.
    """
    def __init__(self, *, spec, context, guard, outer, native, child, probe,
                 fixture, expected_provider, proof_reader, now_ns, deadline_ns,
                 sleep, clock_domain):
        _require(type(spec) is InnerSpec and type(context) is Context
                 and spec.context is context and type(guard) is Handoff
                 and guard.context is context, 'original_context')
        _require(type(native) is NativeLanePorts and type(child) is InnerChild
                 and type(probe) is StrictBuildProbe and type(outer) is OwnerSample,
                 'typed_adapters')
        _require(child.spec is spec and child.context is context
                 and child.guard is guard and child.outer is outer,
                 'original_child_adapter')
        _require(native.attempted is False and native.lock is None
                 and native.refusal is None and native.audit_attempted is False
                 and child._started is False and child._waited is False
                 and child.refusal is None and probe.current is None
                 and probe.pending_capture is None and probe._busy is False
                 and probe._unknown is False and probe.settled_sample_count == 0,
                 'unused_adapters')
        _require(type(deadline_ns) is int and deadline_ns > 0
                 and type(clock_domain) is str and clock_domain
                 and child.clock_domain == clock_domain, 'budget_clock')
        self.spec, self.context, self.guard, self.outer = spec, context, guard, outer
        self.native, self.child, self.probe_source = native, child, probe
        self.fixture, self.expected_provider = fixture, expected_provider
        self.proof_reader, self.now_ns, self.deadline_ns = proof_reader, now_ns, deadline_ns
        self.sleep_port, self.clock_domain = sleep, clock_domain
        self.used = self.probe_attempted = False
        self.acquire_returned = False
        self.acquisition_result = None
        self.initial_probe = self.probe_receipt = None
        self.audit = self.release = self.expected = self.proof_bytes = None
        self.raw = self.expiry = self.first_refusal = None
        self._last_ns = None

    def _retain_call(self, function, retain, *args):
        def effect():
            value = function(*args)
            retain(value)
            return value
        return self.guard.call(effect)

    def _remember(self, exc):
        if self.first_refusal is None:
            self.first_refusal = exc

    def _clock(self):
        value = self.guard.call(self.now_ns)
        _require(type(value) is int and value >= 0
                 and (self._last_ns is None or value >= self._last_ns), 'clock')
        self._last_ns = value
        return value

    def _expire(self, reason):
        if self.expiry is None:
            self.expiry = BridgeExpired(reason)
        self._remember(self.expiry)
        return self.expiry

    def probe(self):
        self.guard.check_interruption()
        if self.native.lock is not None and self._clock() >= self.deadline_ns:
            self._expire('post-lock probe deadline')
            return Probe.UNKNOWN
        self.probe_attempted = True
        receipt = self._retain_call(self.probe_source.sample,
                                    lambda value: setattr(self, 'probe_receipt', value))
        state = receipt.state if type(receipt) is ProbeReceipt else Probe.UNKNOWN
        if self.initial_probe is None:
            self.initial_probe = state
        if state is Probe.UNKNOWN:
            self._remember(receipt if receipt is not None else
                           CustodyError('missing attempted probe receipt'))
        return state

    def sleep(self, seconds):
        _require(type(seconds) is int and seconds == 30, 'sleep_interval')
        if self._clock() + seconds * 1_000_000_000 >= self.deadline_ns:
            raise self._expire('full busy sleep exceeds deadline')
        return self.guard.call(self.sleep_port, seconds)

    def acquire(self, packet, nonce, wrapper):
        def retain(value):
            self.acquisition_result = value
            self.acquire_returned = True
        return self._retain_call(self.native.acquire, retain, packet, nonce, wrapper)

    def verify_lock(self, lock):
        return self.guard.call(self.native.verify_lock, lock)

    def start(self, lock):
        _require(lock is self.native.lock and self.child.refusal is None,
                 'original_start_lock')
        _require(lock.binding.wrapper == lane_process_identity(self.outer.identity)
                 and lock.binding.packet == self.child.packet
                 and lock.binding.nonce == self.child.nonce, 'context_lock_pins')
        return self.guard.call(self.child.start, lock)

    def wait_original(self, child):
        _require(child is self.child.identity, 'issued_wait_identity')
        return self.guard.call(self.child.wait_original, child)

    def read_verified_proof(self, lock, child):
        observation = self.child.observation
        _require(lock is self.native.lock and lock is self.child.lock
                 and child is self.child.identity and self.child.refusal is None
                 and observation is not None
                 and observation.child_wait is self.child.original_wait,
                 'original_proof_observation')
        self._retain_call(self.expected_provider,
                          lambda value: setattr(self, 'expected', value),
                          self.context, lock, self.fixture, child)
        _require(type(self.expected) is ExpectedProof
                 and self.expected.payload.binding == lock.binding
                 and self.expected.payload.child == child, 'expected_binding')
        self._retain_call(self.proof_reader,
                          lambda value: setattr(self, 'proof_bytes', value),
                          self.context, lock, child)
        self.release = compose_release(self.proof_bytes, observation, self.expected,
                                       clock_domain=self.clock_domain)
        return self.release

    def persist_audit(self, audit):
        _require(type(audit) is WrapperAudit and audit.proof is self.release
                 and audit.child_wait is self.child.original_wait
                 and self.native.lock is not None
                 and audit.binding is self.native.lock.binding, 'original_audit')
        self.audit = audit
        return self.guard.call(self.native.persist_audit, audit)

    def unlink_holder(self, lock):
        return self.guard.call(self.native.unlink_holder, lock)

    def remove_directory(self, lock):
        return self.guard.call(self.native.remove_directory, lock)

    def _diagnosis(self, outcome, exception):
        if isinstance(exception, RemovalUncertain) or isinstance(
                self.native.refusal, RemovalUncertain):
            return 'removal-uncertain'
        if self.expiry is not None:
            return 'busy-expired'
        if exception is not None:
            return 'exception'
        if outcome is Outcome.RELEASED:
            return 'released'
        if outcome is Outcome.RETAINED:
            return 'retained'
        if not self.probe_attempted:
            return 'invalid-admission'
        if self.initial_probe is Probe.BUSY:
            return 'initial-busy'
        if self.initial_probe is not Probe.IDLE:
            return 'initial-unknown'
        if (self.acquire_returned is True and self.acquisition_result is None
                and self.native.attempted is True and self.native.lock is None
                and self.native.refusal is None):
            return 'foreign-lock-collision'
        return 'acquisition-unknown'

    def _record(self, outcome, exception):
        return RawOutcome(outcome, exception, self._diagnosis(outcome, exception),
                          self.native, self.child, self.probe_source,
                          self.probe_receipt, self.audit, self.release, self.expected,
                          self.proof_bytes, self.expiry, self.first_refusal)

    def _publication(self, outcome):
        native = self.native
        if (outcome is Outcome.RELEASED and self.release is not None
                and type(self.audit) is WrapperAudit
                and self.audit.proof is self.release
                and self.audit.child_wait is self.child.original_wait
                and native.audit_attempted is True and native.audited is True
                and native.audit_closed is True and native.unlinked is True
                and native.unlink_attempted is True and native.rmdir_attempted is True
                and native.removed is True and native.post_rmdir_state == 'absent'
                and native.refusal is None and self.child.refusal is None):
            return SyntheticPublication(self.audit, self.release, True)
        return None

    def __call__(self, spec):
        _require(not self.used, 'already_used')
        self.used = True
        outcome = exception = None
        try:
            self.guard.check_interruption()
            _require(spec is self.spec, 'original_spec')
            wrapper = lane_process_identity(self.outer.identity)
            # Match run_lane's pure admission without calling any injected port.
            valid = (_hex(self.child.packet, 64) and _hex(self.child.nonce, 32)
                     and _identity(wrapper, wrapper.boot) and wrapper.uid == 503)
            if not valid:
                outcome = Outcome.REFUSED
            else:
                _require(self.native.wrapper == wrapper, 'original_wrapper')
                outcome = run_lane(self, self.child.packet, self.child.nonce, wrapper)
            self.guard.check_interruption()
        except BaseException as exc:
            self._remember(exc)
            self.raw = self._record(None, exc)
            if not isinstance(exc, Exception):
                # Enrol the exact first interruption in the original Handoff.
                self.guard.call(lambda: (_ for _ in ()).throw(exc))
            self.guard.check_interruption()
            exception = exc
        self.raw = self._record(outcome, exception)
        publication = self._publication(outcome) if exception is None else None
        proof = (VerifiedProof(self.context, self.raw, self.release.disposition.value,
                               publication) if publication is not None else None)
        return LaneResult(self.context, self.raw, proof)
