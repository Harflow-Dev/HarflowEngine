"""Inert, injected cooperative lifecycle; no process or host operations."""
import math
from .held_guardian_receipts import (
    Admission, Enrollment, FakeClose, FinalCustody, Input, Observation,
    OwnedCustody, PreClose, Ready, Result,
)


def _time(value):
    return (type(value) in (int, float) and 0 <= value <= 2**52
            and math.isfinite(value))


def _enrollment(value):
    return (type(value) is Enrollment and all(
        type(item) is str and bool(item)
        for item in (value.boot, value.fake, value.writer, value.owner)
    ) and len({value.fake, value.writer, value.owner}) == 3)


class Guardian:
    """Run bounded evidence collection through a deadline-honoring private port."""

    def __init__(self, port, clock):
        self.port, self.clock = port, clock
        self.reasons, self.receipts = [], []
        self.used = False
        self.last = None
        self.clock_valid = True
        self.birth = self._now()
        self.limit = self.birth + 290 if self.birth is not None else None
        self.cap = self.birth + 230 if self.birth is not None else None

    def _bad(self, reason):
        self.reasons.append(reason)

    def _now(self):
        try:
            now = self.clock()
        except BaseException:
            now = None
        if not _time(now) or (self.last is not None and now < self.last):
            self.clock_valid = False
            self._bad('invalid_monotonic_clock')
            return None
        self.last = now
        return now if self.clock_valid else None

    def _deadline(self, span, cap=None):
        now = self._now()
        ceiling = self.cap if cap is None else cap
        if now is None or ceiling is None or now >= ceiling:
            self._bad('expired_evidence_window')
            return None
        return min(now + span, ceiling)

    def _call(self, name, args, deadline, expected, nonblocking=False):
        start = self._now()
        if not nonblocking and (deadline is None or start is None or start >= deadline):
            self._bad(name + ':not_started')
            return None, start, start
        if name == 'settle_owned' and (
                deadline is None or start is None or start >= deadline):
            deadline, args = None, (None,)
        try:
            receipt = getattr(self.port, name)(*args)
        except BaseException as exc:
            self._bad(name + ':exception:' + type(exc).__name__)
            receipt = None
        end = self._now()
        self.receipts.append((name, receipt, start, end, deadline))
        valid = type(receipt) is expected
        valid = valid and start is not None and end is not None
        valid = valid and (deadline is not None and end <= deadline)
        if not valid:
            self._bad(name + ':invalid_or_late')
            return None, start, end
        return receipt, start, end

    def _admit(self):
        deadline = self.birth + 30 if self.birth is not None else None
        admission, _, _ = self._call('admit', (deadline,), deadline, Admission)
        if admission is None or not _enrollment(admission.enrollment):
            self._bad('admission:invalid')
            return None, False
        enrollment = admission.enrollment
        ready_at = self._now()
        if ready_at is None:
            self._bad('ready:invalid_clock')
            return enrollment, False
        deadline = self.birth + 31
        ready, _, _ = self._call('ready', (admission, ready_at, deadline), deadline, Ready)
        if ready is None:
            return enrollment, False
        deadline = min(ready_at + 90, self.cap)
        value, _, _ = self._call('read_input', (deadline,), deadline, Input)
        eof = value is not None and type(value.kind) is str and value.kind == 'eof'
        if not eof:
            self._bad('input:not_eof')
        return enrollment, eof

    def _observe(self, enrollment, close_end):
        ordered = enrollment is not None and close_end is not None
        previous = close_end
        for role in ('fake', 'writer', 'owner'):
            deadline = self._deadline(10)
            if previous is not None and deadline is not None:
                deadline = min(deadline, previous + 10)
            if enrollment is None:
                self._bad(role + ':missing_enrollment')
                ordered = False
                continue
            row, start, end = self._call(
                'observe', (role, enrollment, deadline), deadline, Observation)
            valid = row is not None
            if valid:
                valid = (all(type(v) is str for v in (
                             row.role, row.boot, row.identity, row.outcome))
                         and row.role == role and row.boot == enrollment.boot
                         and row.identity == getattr(enrollment, role)
                         and type(row.contrary) is bool and not row.contrary
                         and row.outcome == 'dead'
                         and _time(row.start) and _time(row.end)
                         and start <= row.start <= row.end <= end
                         and previous is not None and previous < row.start)
            if not valid:
                self._bad(role + ':unordered_or_unresolved')
                ordered = False
            previous = end
        return ordered

    def _final(self, enrollment):
        deadline = self._deadline(15)
        final, start, end = self._call(
            'final_census', (enrollment, deadline), deadline, FinalCustody)
        valid = final is not None
        if valid:
            valid = (type(final.boot) is str and bool(final.boot)
                     and type(final.known_not_acquired) is bool
                     and ((enrollment is None and final.known_not_acquired)
                          or (enrollment is not None and not final.known_not_acquired
                              and final.boot == enrollment.boot))
                     and all(type(v) is bool and v for v in (
                         final.roles_absent, final.discovery_absent, final.holders_clear))
                     and _time(final.observed_at) and start <= final.observed_at <= end)
        if not valid:
            self._bad('final_census:unresolved')
        return valid

    def _settle(self):
        deadline = self._deadline(60, self.limit)
        owned, start, end = self._call(
            'settle_owned', (deadline,), deadline, OwnedCustody, nonblocking=True)
        valid = owned is not None
        if valid:
            valid = (type(owned.complete) is bool and owned.complete
                     and type(owned.clean) is bool and _time(owned.observed_at)
                     and start <= owned.observed_at <= end)
        if not valid:
            self._bad('settle_owned:unresolved')
        return valid, valid and owned.clean

    def run(self):
        if self.used:
            raise RuntimeError("guardian already consumed")
        self.used = True
        enrollment, eof = self._admit()
        deadline = self._deadline(5)
        pre, start, end = self._call('pre_close', (enrollment, deadline), deadline, PreClose)
        if pre is not None and not (_time(pre.observed_at)
                                    and start <= pre.observed_at <= end):
            self._bad('pre_close:invalid_time')
            pre = None
        # Always attempt the one cooperative close, including after clock failure.
        close, attempt, completion = self._call(
            'close_fake', (), self.cap, FakeClose, nonblocking=True)
        control_clear = (close is not None and type(close.status) is str
                         and (close.status == 'closed' or (enrollment is None
                              and close.status == 'known_not_owned')))
        closed = control_clear and close.status == 'closed'
        if not control_clear:
            self._bad('close_fake:unresolved')
        ordered = self._observe(enrollment, completion if close is not None else attempt)
        final = self._final(enrollment)
        owned, clean = self._settle()
        custody = final and owned and control_clear and self.clock_valid
        qualified = (custody and clean and eof and pre is not None and closed
                     and ordered and not self.reasons)
        return Result(tuple(self.receipts), tuple(self.reasons), qualified,
                      custody, not custody)
