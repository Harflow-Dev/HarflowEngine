"""Bounded synthetic recovery ordering; errors preserve without cleanup signals."""
import hashlib
import json
import time
from .observer import ExactRefusal
from .policy import CustodyError

def reply_evidence(value):
    """Bounded JSON-safe raw result; protocol objects retain their exact type."""
    kind = type(value).__module__ + '.' + type(value).__qualname__
    if type(value) is ExactRefusal:
        return dict(type=kind, value='refused')
    if isinstance(value, bytes):
        return dict(type=kind, bytes=len(value), sha256=hashlib.sha256(value).hexdigest(),
                    hex=value.hex() if len(value) <= 2048 else None)
    try:
        encoded = json.dumps(value, allow_nan=False, ensure_ascii=False,
                             separators=(',', ':')).encode('utf-8')
    except (TypeError, ValueError, RecursionError, UnicodeError):
        return dict(type=kind[:256], json_safe=False)
    if len(encoded) > 8192:
        return dict(type=kind[:256], bytes=len(encoded),
                    sha256=hashlib.sha256(encoded).hexdigest(), exceeds_frame_cap=True)
    return dict(type=kind[:256], value=value)


class Rehearsal:
    def __init__(self, observer, owner, audit, deadline, *, clock=time.monotonic,
                 sleep=time.sleep, census=None):
        self.observer, self.owner, self.audit = observer, owner, audit
        self.deadline, self.clock, self.sleep = deadline, clock, sleep
        self.census = census
        self.waits = {}
        self.requests = 0

    def phase(self, seconds=8):
        deadline = min(self.deadline, self.clock() + seconds)
        if deadline <= self.clock():
            raise CustodyError('case deadline; preserve')
        self.observer.phase_deadline = deadline
        return deadline

    def observe(self, role):
        self.requests += 1
        if self.requests > 128 or self.clock() >= self.observer.phase_deadline:
            raise CustodyError('recovery request budget')
        state = self.observer.observe(role)
        self.audit.write('observation', role=role, value=state)
        if state not in {'matching', 'dead', 'exited'}:
            raise CustodyError('unknown or changed original identity; preserve')
        return state

    def wait_state(self, role, allowed, deadline, *, interval=.2):
        while self.clock() < deadline:
            value = self.observe(role)
            if value in allowed:
                return value
            self.sleep(min(interval, max(0, deadline - self.clock())))
        raise CustodyError('role observation deadline; preserve')

    def pre_reap(self, role, deadline):
        allowed = {('exited', 'zombie'), ('pending', 'live'),
                   ('pending', 'transition'), ('pending', 'bsdinfo-unavailable'),
                   ('unknown', 'identity'), ('unknown', 'boot'), ('unknown', 'parent'),
                   ('unknown', 'status'), ('unknown', 'deadline')}
        if role not in {'writer', 'owner'}:
            raise CustodyError('pre-reap original role required')
        while self.clock() < deadline:
            self.requests += 1
            if self.requests > 128 or self.clock() >= self.observer.phase_deadline:
                raise CustodyError('recovery request budget')
            reply = self.audited_call('pre-reap', lambda: self.observer.request(
                f'pre-reap {role}', timeout=max(.001, deadline - self.clock())), role=role)
            fields = reply.split(' ') if type(reply) is str else []
            if (len(fields) != 4 or fields[:2] != ['pre-reap', role]
                    or tuple(fields[2:]) not in allowed or self.clock() >= deadline):
                raise CustodyError('pre-reap protocol or deadline; preserve')
            state, reason = fields[2:]
            self.audit.write('pre-reap-observation', role=role, state=state, reason=reason)
            if state == 'unknown':
                raise CustodyError('pre-reap unknown; preserve')
            if state == 'exited':
                return 'exited'
            self.sleep(min(.2, max(0, deadline - self.clock())))
        raise CustodyError('pre-reap deadline; preserve')

    def audited_call(self, event, call, **context):
        try:
            reply = call()
        except Exception as exc:
            self.audit.write(event + '-error', **context,
                             error_type=type(exc).__name__[:256], error=str(exc)[:2048])
            raise
        self.audit.write(event + '-raw', **context, reply=reply_evidence(reply))
        return reply

    def owner_command(self, action, deadline=None):
        limit = self.phase() if deadline is None else deadline
        reply = self.audited_call('owner-command',
                    lambda: self.owner.command(action, limit), action=action)
        if (not isinstance(reply, dict) or set(reply) != {'nonce', 'event', 'action', 'waits'}
                or reply['nonce'] != self.owner.nonce or reply['event'] != 'waits'
                or reply['action'] != action or not isinstance(reply['waits'], dict)
                or any(k not in {'fake', 'writer', 'extra'} or type(v) is not int
                       for k, v in reply['waits'].items())
                or any(reply['waits'].get(k) != v for k, v in self.waits.items())):
            raise CustodyError('owner actual wait frame differs')
        self.waits = reply['waits']
        self.audit.write('owner-reported-actual-waits', action=action, waits=self.waits)
        return self.waits

    def _signal(self, role, action, deadline):
        self.requests += 1
        if self.requests > 128 or self.clock() >= deadline:
            raise CustodyError('signal request deadline; preserve')
        self.audit.write('signal-intention', role=role, action=action)
        result = self.observer.signal(role, action)
        received = self.clock()
        self.audit.write('signal-result', role=role, action=action, result=result)
        if result != 'signal sent' or received >= deadline:
            raise CustodyError('signal reply unknown or late; preserve')
        return received

    def signal_role(self, role, resistant=False):
        if role not in {'writer', 'owner'} or self.waits.get('fake') != 0:
            raise CustodyError('signal ordering')
        if role == 'owner' and set(self.waits) != {'writer', 'fake'}:
            raise CustodyError('original child waits required before owner signal')
        deadline = self.phase()
        if self.observe(role) != 'matching':
            raise CustodyError('signal requires matching original role')
        received = self._signal(role, 'term', deadline)
        if resistant:
            while self.clock() - received < 2:
                if self.observe(role) != 'matching':
                    raise CustodyError('resistant role unexpectedly exited')
                remaining = max(0, 2 - (self.clock() - received))
                if remaining:
                    self.sleep(min(.2, remaining))
            if deadline - self.clock() <= 0 or self.observe(role) != 'matching':
                raise CustodyError('escalation deadline or identity')
            self._signal(role, 'kill', deadline)
        return self.pre_reap(role, deadline)

    def refusal(self, role):
        deadline = self.phase()
        if self.census is None:
            raise CustodyError('negative probe requires bounded census')
        before = {name: self.observe(name) for name in ('fake', 'writer', 'owner')}
        expected = ({'fake': 'dead', 'writer': 'dead', 'owner': 'matching'}
                    if role == 'owner' else
                    {'fake': 'dead', 'writer': 'matching', 'owner': 'dead'})
        if before != expected:
            raise CustodyError('negative probe preconditions differ')
        self.census(role, deadline)
        self.audit.write('refusal-intention', role=role, inferred_blocker=(
            'extra original-group child' if role == 'owner' else 'original owner absent'))
        self.requests += 1
        if self.requests > 128:
            raise CustodyError('recovery request budget')
        result = self.audited_call('refusal', lambda: self.observer.request(
                    f'signal {role} term', timeout=max(.001, deadline - self.clock()),
                    exact_refusal=True), role=role, action='term')
        if isinstance(result, str) and result == 'signal sent':
            self.audit.write('unexpected-signal-sent', role=role, action='term',
                             source='refusal-probe')
        if type(result) is not ExactRefusal or self.clock() >= deadline:
            raise CustodyError('exact policy refusal required')
        self.audit.write('exact-refusal', role=role, observer_reason_reported=False,
                         blocker_proven=False)
        if self.observe(role) != 'matching':
            raise CustodyError('refused original target no longer matching')

    def owner_wait(self, expected):
        code = self.owner.wait(self.phase())
        self.audit.write('guardian-owned-actual-owner-wait', code=code)
        if code != expected:
            raise CustodyError('owner wait differs')
        self.wait_state('owner', {'dead'}, self.phase())

    def run_case(self, case):
        if case not in 'ABCD' or len(case) != 1:
            raise CustodyError('unknown case')
        fake_deadline = self.phase(5)
        self.owner_command('finish-fake', fake_deadline)
        if self.waits != {'fake': 0}:
            raise CustodyError('cooperative fake wait differs')
        self.wait_state('fake', {'dead'}, fake_deadline)
        if case in 'AB':
            if self.signal_role('writer', case == 'B') != 'exited':
                raise CustodyError('pre-reap writer exit not observed')
            self.owner_command('reap-writer')
            expected = -9 if case == 'B' else -15
            if self.waits != {'fake': 0, 'writer': expected}:
                raise CustodyError('actual writer signal wait differs')
            self.wait_state('writer', {'dead'}, self.phase())
            self.signal_role('owner', case == 'B')
            self.owner_wait(expected)
        elif case == 'C':
            self.owner_command('finish-writer')
            if self.waits != {'fake': 0, 'writer': 0}:
                raise CustodyError('cooperative writer wait differs')
            self.wait_state('writer', {'dead'}, self.phase())
            self.refusal('owner')
            self.owner_command('finish')
            if self.waits != {'fake': 0, 'writer': 0, 'extra': 0}:
                raise CustodyError('extra child wait differs')
            self.owner_wait(0)
        else:
            self.owner_command('abandon')
            self.owner_wait(0)
            self.refusal('writer')
            # With the shared 5 Hz bootstrap gate, a 51s orphan lifetime uses
            # at most 95 half-second tail samples; 25 prior + 5 final = 125.
            self.wait_state('writer', {'dead'}, self.phase(max(0, self.deadline - self.clock())), interval=.5)
        self.audit.write('case-order-complete', case=case)
