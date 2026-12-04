"""Effect-injected held-writer coordination; no system or live entry defaults.

Ports must enforce their documented read bounds and retain their original actor
registries even on exceptions. This coordinator never reads or waits a child.
"""
from dataclasses import dataclass
import hashlib
import re
from typing import Callable
from .held_writer_checkpoint import PairEvidence, Projection
from .policy import CustodyError

NS = 1_000_000_000


@dataclass(frozen=True)
class SpawnBinding:
    spec_path: str
    expected_parent: object
    expected_boot: str
    expected_groups: tuple
    prespawn_ns: int


@dataclass(frozen=True)
class SpawnResult:
    kind: str  # pre_call_refused, original, uncertain
    original: object = None
    pre_spawn_settled: bool = False


@dataclass(frozen=True)
class Ready:
    ready_ns: int
    admission: object


@dataclass(frozen=True)
class Sample:
    start_ns: int
    end_ns: int
    evidence: object
    accepted: bool


@dataclass(frozen=True)
class CollectorEvidence:
    start_ns: int
    wait_ns: int
    stdout_eof_ns: int
    stderr_eof_ns: int
    accepted: bool


@dataclass(frozen=True)
class FinalReceipt:
    """Closed-schema reader's authenticated bytes and separately verified facts.

    The reader must verify the closed guardian receipt schema and original-role
    disposition; these booleans cannot be supplied by an untrusted JSON caller.
    """
    raw: bytes
    nonce: str
    boot: str
    guardian_return_allowed: bool
    qualification_candidate: bool
    disposition_complete: bool


@dataclass(frozen=True)
class Ports:
    now_ns: Callable
    spawn: Callable
    keeper_factory: Callable
    ready: Callable
    sample: Callable
    fresh_gate: Callable
    collector_start: Callable
    collector_finish: Callable
    collector_finalize: Callable
    sampler_settled: Callable
    final_receipt: Callable
    observe_keeper: Callable
    pair: Callable
    journal: Callable


@dataclass(frozen=True)
class Outcome:
    kind: str  # confirmed, adverse_settled, pre_effect_refusal, unresolved
    reasons: tuple
    original: object
    pipes: tuple
    keeper: object
    collector_attempted: bool
    evidence_deadline_ns: int | None


class Supervisor:
    """One-shot coordinator. Retain this object for unresolved preservation.

    keeper_factory returns the sole original pipe/wait owner with start(),
    request_stop() and frozen snapshot. observe_keeper(predicate, deadline_ns) schedules
    that independent owner, never takes its handles. Sampler and collector ports
    own separate registries, and must preserve invocation uncertainty themselves.
    All deadlines use the same integer monotonic clock. Ports must be bounded;
    Python cannot interrupt a stuck injected callback.
    """
    def __init__(self, ports, *, spec_path, expected_parent, expected_boot,
                 expected_groups, nonce):
        self.p = ports
        self.binding = (spec_path, expected_parent, expected_boot, expected_groups)
        self.boot, self.nonce = expected_boot, nonce
        self.original = self.keeper = None
        self.pipes = ()
        self.deadline = self.last = None
        self.reasons = []
        self.attempted = self.used = False
        self.stop_failed = self.interrupted = self.stop_requested = False
        self._returned_outcome = None
        self._collector_noncreation_bound = False

    def _time(self):
        value = self.p.now_ns()
        if (type(value) is not int or not 0 < value <= 2**63-1
                or self.last is not None and value < self.last):
            raise ValueError('authoritative_clock_invalid')
        self.last = value
        return value

    def _call(self, deadline, function, *args):
        if self._time() >= deadline:
            raise ValueError('evidence_deadline')
        result = function(*args, deadline)
        if self._time() >= deadline:
            raise ValueError('evidence_deadline')
        return result

    def _reason(self, reason):
        if len(self.reasons) < 32:
            self.reasons.append(str(reason)[:256])

    def _stop(self):
        if self.keeper is not None and not self.stop_requested:
            self.stop_requested = True
            try:
                self.keeper.request_stop()
            except BaseException as exc:
                self.stop_failed = True
                self.interrupted = self.interrupted or not isinstance(exc, Exception)
                self._reason('stop_request:' + type(exc).__name__ + ':' + str(exc))

    def _outcome(self, kind):
        result = Outcome(kind, tuple(self.reasons), self.original, self.pipes,
                         self.keeper, self.attempted, self.deadline)
        self._returned_outcome = result
        return result

    def _journal(self, event):
        self._call(self.deadline, self.p.journal, event)

    def run(self):
        if self.used:
            raise RuntimeError('supervisor_one_shot')
        self.used = True
        ready = second = None
        try:
            start = self._time()
            binding = SpawnBinding(*self.binding, start)
            # An exception here never establishes pre-effect refusal.
            spawned = self.p.spawn(binding)
            # Retain the returned original and handles before any clock/setup work.
            self.original = getattr(spawned, 'original', None)
            if self.original is not None:
                self.pipes = tuple(getattr(self.original, name, None)
                                   for name in ('stdin', 'stdout', 'stderr'))
            if type(spawned) is not SpawnResult:
                raise ValueError('spawn_result_invalid')
            if (spawned.kind == 'pre_call_refused' and self.original is None
                    and spawned.pre_spawn_settled is True):
                return self._outcome('pre_effect_refusal')
            if spawned.kind != 'original' or self.original is None:
                raise ValueError('spawn_invocation_uncertain')
            if any(pipe is None for pipe in self.pipes) or len({id(p) for p in self.pipes}) != 3:
                raise ValueError('original_pipes_incomplete_or_aliased')
            complete = self._time()
            self.deadline = complete + 305*NS
            if self.deadline > 2**63-1:
                raise ValueError('evidence_deadline_overflow')
            self.keeper = self.p.keeper_factory(self.original, start, complete)
            self.keeper.start()
            if getattr(self.keeper, 'setup_error', None) is not None:
                raise ValueError('keeper_setup_failed')
            ready, second = self._readiness(start, complete)
            healthy = True
        except BaseException as exc:
            self._reason(type(exc).__name__ + ':' + str(exc))
            healthy = False
            self._stop()
            if not isinstance(exc, Exception) or self.interrupted or self.stop_failed:
                return self._outcome('unresolved')
        if self.original is None or self.keeper is None or self.deadline is None:
            return self._outcome('unresolved')
        return self._settle(healthy, ready, second)

    def _readiness(self, start, complete):
        self._call(min(self.deadline, complete+36*NS), self.p.observe_keeper,
                   lambda snap: snap.ready_frame is not None or snap.done)
        snapshot = self.keeper.snapshot
        if snapshot.clean_ready is not True:
            raise ValueError('initial_keeper_not_clean')
        if (type(snapshot.ready_ns) is not int
                or type(snapshot.ready_received_ns) is not int
                or not start <= snapshot.ready_ns <= snapshot.ready_received_ns
                or not complete <= snapshot.ready_received_ns <= self._time()):
            raise ValueError('initial_keeper_ready_time_invalid')
        ready = self._call(min(self.deadline, snapshot.ready_ns+30*NS),
                           self.p.ready, snapshot)
        if (type(ready) is not Ready or type(ready.ready_ns) is not int
                or ready.ready_ns != snapshot.ready_ns
                or not start <= ready.ready_ns <= self._time()):
            raise ValueError('ready_invalid')
        phase = min(self.deadline, ready.ready_ns + 60*NS)
        first_floor = self._time()
        first = self._call(min(phase, ready.ready_ns+30*NS), self.p.sample, ready)
        self._sample(first, max(ready.ready_ns, first_floor), min(phase, ready.ready_ns+30*NS))
        fresh = self.keeper.snapshot
        if (fresh.clean_ready is not True or self._call(
                min(phase, ready.ready_ns+30*NS), self.p.fresh_gate, fresh, ready) is not True):
            raise ValueError('fresh_keeper_admission_refused')
        selection = self._time()
        selection_deadline = min(phase, ready.ready_ns+30*NS)
        if selection >= selection_deadline:
            raise ValueError('collector_selection_deadline')
        # No fallible operation between the attempt marker and selector call.
        self.attempted = True
        self.p.collector_start(ready.admission, selection_deadline)
        if self._time() >= selection_deadline:
            raise ValueError('collector_selection_deadline')
        collected = self._call(phase, self.p.collector_finish)
        received_ns = self._time()
        if (type(collected) is not CollectorEvidence or collected.accepted is not True
                or not all(type(v) is int and selection <= v <= received_ns
                           and v < phase for v in
                    (collected.start_ns, collected.wait_ns,
                     collected.stdout_eof_ns, collected.stderr_eof_ns))
                or collected.start_ns >= ready.ready_ns+30*NS
                or first.end_ns >= collected.start_ns
                or collected.start_ns > min(collected.wait_ns,
                    collected.stdout_eof_ns, collected.stderr_eof_ns)):
            raise ValueError('collector_original_evidence_invalid')
        second_floor = self._time()
        second = self._call(phase, self.p.sample, ready)
        self._sample(second, max(second_floor, collected.wait_ns+1,
                     collected.stdout_eof_ns+1, collected.stderr_eof_ns+1), phase)
        self._stop()
        if self.stop_failed:
            raise ValueError('cooperative_stop_failed')
        self.pair_inputs = (ready, first, second, collected)
        return ready, second

    def _settle(self, healthy, ready, second):
        try:
            collector_ok = not self.attempted
            sampler_ok = False
            # One failed evidence port cannot suppress another port's permitted
            # independent settlement attempt. No attempt extends the outer cap.
            if self.attempted:
                try:
                    collector_ok = self._call(self.deadline, self.p.collector_finalize) is True
                except Exception as exc:
                    self._reason('collector_final:' + type(exc).__name__ + ':' + str(exc))
            try:
                sampler_ok = self._call(self.deadline, self.p.sampler_settled) is True
            except Exception as exc:
                self._reason('sampler_final:' + type(exc).__name__ + ':' + str(exc))
            self._call(self.deadline, self.p.observe_keeper, lambda snap: snap.done)
            snapshot = self.keeper.snapshot
            if (not snapshot.stdout_eof or not snapshot.stderr_eof
                    or type(snapshot.wait_status) is not int):
                raise ValueError('guardian_original_custody_incomplete')
            receipt = self._call(self.deadline, self.p.final_receipt, snapshot)
            self._final(snapshot, receipt)
            if not collector_ok or not sampler_ok or self.stop_failed:
                raise ValueError('independent_custody_or_journal_incomplete')
            if snapshot.wait_status == 76:
                if receipt.qualification_candidate:
                    raise ValueError('conflicting_guardian_status')
                healthy = False
            elif snapshot.wait_status != 0 or not receipt.qualification_candidate:
                raise ValueError('guardian_status_not_returnable')
            if healthy:
                healthy = self._healthy(snapshot, ready, second)
            self._journal(dict(event='supervisor_settled', healthy=healthy))
            return self._outcome('confirmed' if healthy else 'adverse_settled')
        except BaseException as exc:
            self._reason(type(exc).__name__ + ':' + str(exc))
            self._stop()
            return self._outcome('unresolved')

    def _healthy(self, snapshot, ready, second):
        r, pre, post, c = self.pair_inputs
        if self._time() >= self.deadline:
            raise ValueError('evidence_deadline')
        rejected = False
        try:
            comparison = self.p.pair(r.ready_ns,
                c.start_ns, max(c.stdout_eof_ns, c.stderr_eof_ns),
                snapshot.close_started_ns, snapshot.close_completed_ns,
                pre.evidence, post.evidence)
        except CustodyError:
            rejected = True
        if self._time() >= self.deadline:
            raise ValueError('evidence_deadline')
        if rejected:
            self._reason('checkpoint_pair_refused')
            return False
        if type(comparison) is not PairEvidence:
            raise ValueError('checkpoint_pair_result_invalid')
        if (snapshot.stderr or snapshot.pending or snapshot.faults
                or snapshot.close_reason != 'requested'
                or type(snapshot.close_started_ns) is not int
                or type(snapshot.close_completed_ns) is not int
                or not second.end_ns < snapshot.close_started_ns
                <= snapshot.close_completed_ns <= ready.ready_ns+70*NS
                or snapshot.close_error is not None):
            self._reason('guardian_healthy_close_refused')
            return False
        return True

    def _sample(self, sample, minimum, deadline):
        if (type(sample) is not Sample or sample.accepted is not True
                or type(sample.start_ns) is not int or type(sample.end_ns) is not int
                or not minimum <= sample.start_ns < sample.end_ns < deadline
                or sample.end_ns > self._time()
                or type(sample.evidence) is not Projection
                or sample.evidence.start_ns != sample.start_ns
                or sample.evidence.end_ns != sample.end_ns):
            raise ValueError('held_sample_invalid')

    def _final(self, snapshot, receipt):
        if (type(receipt) is not FinalReceipt or type(receipt.raw) is not bytes
                or not 0 < len(receipt.raw) <= 16384
                or receipt.nonce != self.nonce or receipt.boot != self.boot
                or not self.boot or receipt.guardian_return_allowed is not True
                or receipt.disposition_complete is not True
                or type(receipt.qualification_candidate) is not bool):
            raise ValueError('guardian_final_receipt_invalid')
        expected = (b'D16-HELD-FINAL ' + self.nonce.encode('ascii') + b' '
                    + hashlib.sha256(receipt.raw).hexdigest().encode('ascii') + b'\n')
        if snapshot.final_frame != expected or not re.fullmatch(
                r'[0-9a-f]{32}', self.nonce):
            raise ValueError('guardian_final_digest_invalid')
