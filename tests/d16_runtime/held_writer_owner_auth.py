"""Mock-only foreground authentication handoff with mandatory injected ports.

A separately reviewed host must establish single-writer attribute publication
semantics. No system adapter, thread, subprocess or authentication is selected.
Observable guarded interruptions preserve first-interruption identity. Repeated
asynchronous interruptions inside exception handlers cannot be made atomic by
this module; no signal policy is installed. Failed passive observation preserves
the published original/worker without claiming settlement or selecting effects.
"""
from dataclasses import dataclass, field
import os

from .held_writer_owner_handoff import (
    AuthResult, Classification, Context, GateResult, OwnedStatus,
)
from .held_writer_native_wait import NativeWait
from .policy import CustodyError


@dataclass(frozen=True)
class Ports:
    """Trusted injected operations; receipt must retain raw objects thread-safely.

    start_worker returns WorkerStarted for the exact non-daemon callback.
    retain preserves the original
    even if subsequent registration fails. native_wait returns the sole owned
    exact fresh NativeWait façade. No port may perform fallback reaping.
    """
    start_worker: object
    popen: object
    retain: object
    native_wait: object
    park: object
    passive_park: object
    now_ns: object
    receipt: object


@dataclass(frozen=True)
class WorkerStarted:
    """Trusted start adapter receipt, not inferred from later child settlement."""
    callback: object
    original: object


@dataclass(frozen=True)
class Published:
    original: object


@dataclass(frozen=True)
class Completion:
    original: object
    waiter: object = None
    raw: object = None
    status: object = None
    error: BaseException | None = None


_CLOSED = object()


@dataclass
class Record:
    # Each slot has exactly one writer: foreground slot; worker ack/completion.
    slot: object = None
    ack: object = None
    completion: Completion | None = None
    original: object = None
    retained: object = None
    worker: object = None
    first_interruption: BaseException | None = None
    errors: list = field(default_factory=list)
    worker_errors: list = field(default_factory=list)
    error_count: int = 0
    last_error: object = None
    observation_blocked: bool = False


class ForegroundAuth:
    """One use; unresolved custody remains reachable through record forever."""
    def __init__(self, ports):
        if type(ports) is not Ports:
            raise CustodyError('typed foreground authentication ports')
        self.ports = ports
        self.record = Record()
        self.used = False

    def _error(self, exc):
        if not any(item[0] is exc for item in self.record.errors):
            self.record.error_count += 1
            self.record.last_error = (exc, exc.__traceback__)
            if len(self.record.errors) < 32:
                self.record.errors.append(self.record.last_error)
        if not isinstance(exc, Exception) and self.record.first_interruption is None:
            self.record.first_interruption = exc

    def _emit_worker(self, kind, value):
        self.ports.receipt(kind, value)

    def _worker(self):
        original = waiter = raw = status = None
        try:
            while self.record.slot is None:
                self.ports.park(0.01)
            transfer = self.record.slot
            if transfer is _CLOSED:
                self.record.ack = _CLOSED
                self._emit_worker('auth-idle-abandoned', _CLOSED)
                self.record.completion = Completion(None)
                return
            if type(transfer) is not Published or transfer.original is None:
                raise CustodyError('invalid original transfer')
            original = transfer.original
            self.record.ack = transfer
            if (type(original.pid) is not int or not 0 < original.pid <= 2**31 - 1
                    or original.returncode is not None
                    or any(getattr(original, name) is not None
                           for name in ('stdin', 'stdout', 'stderr'))):
                raise CustodyError('fresh inherited-stream original required')
            pid = original.pid
            waiter = self.ports.native_wait(original)
            self._fresh_waiter(waiter, original, pid)
            while status is None:
                try:
                    status = waiter.poll()
                finally:
                    raw = waiter.raw_result
                    status = waiter.returncode
                if status is None:
                    self.ports.park(0.01)
            result = Completion(original, waiter, raw, status)
            self._emit_worker('auth-original-wait', result)
            self.record.completion = result
        except BaseException as exc:
            self.record.worker_errors.append((exc, exc.__traceback__))
            self.record.completion = Completion(original, waiter, raw, status, exc)

    def _fresh_waiter(self, waiter, original, pid):
        if (type(waiter) is not NativeWait or waiter.original is not original
                or type(waiter.pid) is not int or waiter.pid != pid
                or type(original.pid) is not int or original.pid != pid
                or original.returncode is not None
                or waiter.raw_result is not None or waiter.returncode is not None
                or waiter._status is not None or waiter._refusal is not None
                or waiter._busy is not False or waiter._last_ns is not None
                or waiter._refusal_recorded is not False
                or any(getattr(waiter, name) is not getattr(original, name)
                       for name in ('stdin', 'stdout', 'stderr'))):
            raise CustodyError('fresh matching original NativeWait required')

    def _observe(self, transfer):
        last_ns, clock_enabled, primary_park = None, True, True
        passive_interruptions = 0
        while True:
            if clock_enabled:
                try:
                    now = self.ports.now_ns()
                    if (type(now) is not int or now < 0
                            or (last_ns is not None and now < last_ns)):
                        raise CustodyError('authentication observation clock')
                    last_ns = now
                except BaseException as exc:
                    self._error(exc)
                    clock_enabled = False
            if self.record.completion is not None:
                break
            park = self.ports.park if primary_park else self.ports.passive_park
            try:
                park(0.01)
            except BaseException as exc:
                self._error(exc)
                if primary_park:
                    primary_park = False
                else:
                    passive_interruptions += 1
                    if (isinstance(exc, Exception) or passive_interruptions >= 2):
                        self.record.observation_blocked = True
                        raise
        if self.record.ack is not transfer:
            self._error(CustodyError('original transfer not acknowledged'))
        return self.record.completion

    def _guarded_finish(self, context, transfer):
        try:
            return self._finish(context, transfer)
        except BaseException as exc:
            self._error(exc)
            if (type(transfer) is Published
                    and self.record.completion is None
                    and not self.record.observation_blocked):
                try:
                    # Direct known implementation survives an injected entry
                    # interruption; it never constructs or polls another waiter.
                    ForegroundAuth._observe(self, transfer)
                except BaseException as later:
                    self._error(later)
                    self.record.observation_blocked = True
            if self.record.first_interruption is not None:
                raise self.record.first_interruption
            raise

    def _finish(self, context, transfer):
        completion = self._observe(transfer)
        interruption = self.record.first_interruption
        if interruption is not None:
            raise interruption
        if self.record.errors:
            raise self.record.errors[0][0]
        if completion.error is not None:
            raise completion.error
        if transfer is _CLOSED:
            raise CustodyError('authentication original not transferred')
        raw = completion.raw
        if (completion.original is not transfer.original
                or type(raw) is not tuple or len(raw) != 2
                or any(type(x) is not int for x in raw)
                or raw[0] != transfer.original.pid
                or not 0 <= raw[1] <= 65535
                or raw[1] & 255 != 0 or not os.WIFEXITED(raw[1])
                or type(completion.status) is not int
                or completion.status != os.WEXITSTATUS(raw[1])):
            raise CustodyError('ordinary original authentication status required')
        status = OwnedStatus(transfer.original, raw[1], completion, context)
        classification = (Classification.ACCEPTED if completion.status == 0
                          else Classification.REFUSED)
        return AuthResult(context, classification, status)

    def authenticate(self, context, gate):
        if self.used:
            raise CustodyError('authentication invocation consumed')
        self.used = True
        if (type(context) is not Context or type(gate) is not GateResult
                or gate.context is not context or gate.evidence is None
                or gate.classification is not Classification.ACCEPTED):
            raise CustodyError('approved outer gate required before worker')
        callback = self._worker
        try:
            started = self.ports.start_worker(callback, daemon=False)
            self.record.worker = started
            if (type(started) is not WorkerStarted
                    or started.callback is not callback or started.original is None):
                raise CustodyError('positive exact authentication worker start required')
        except BaseException as exc:
            self._error(exc)
            self.record.slot = _CLOSED
            raise
        transfer = None
        try:
            if (self.record.slot is not None or self.record.ack is not None
                    or self.record.completion is not None):
                raise CustodyError('authentication worker failed while prepared')
            original = self.ports.popen(
                ('/usr/bin/sudo', '-v'), stdin=None, stdout=None, stderr=None,
                close_fds=True, pass_fds=())
            self.record.original = original
            if original is None:
                raise CustodyError('missing original authentication handle')
            self.record.retained = self.ports.retain(original)
            if self.record.ack is not None or self.record.completion is not None:
                raise CustodyError('authentication worker lost before publication')
            transfer = Published(original)
            self.record.slot = transfer
            if self.record.slot is not transfer:
                raise CustodyError('original publication uncertain')
            return self._guarded_finish(context, transfer)
        except BaseException as exc:
            self._error(exc)
            # Never overwrite a positively published original, even on KI.
            observed = self.record.slot
            if type(observed) is Published:
                if (not self.record.observation_blocked
                        and self.record.completion is None):
                    try:
                        ForegroundAuth._observe(self, observed)
                    except BaseException as later:
                        self._error(later)
                        self.record.observation_blocked = True
                if self.record.first_interruption is not None:
                    raise self.record.first_interruption
                raise
            elif observed is None:
                self.record.slot = _CLOSED
                transfer = _CLOSED
            else:
                raise
        return self._guarded_finish(context, transfer)
