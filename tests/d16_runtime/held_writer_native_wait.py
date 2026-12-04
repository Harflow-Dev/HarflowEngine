"""Strict injected original-child wait façade; importing performs no effects."""
import math
import os
import signal
import subprocess

from .policy import CustodyError


class NativeWait:
    """Retain an exact original. Caller exclusively owns this wrapper and child."""

    def __init__(self, original, *, original_type, waitpid, now_ns, park, recorder):
        if type(original) is not original_type:
            raise CustodyError('native original type')
        if type(original.pid) is not int or not 0 < original.pid <= 2**31 - 1 or original.returncode is not None:
            raise CustodyError('native original identity')
        self.original = original
        self._pid = original.pid
        self.stdin, self.stdout, self.stderr = original.stdin, original.stdout, original.stderr
        self._waitpid, self._now_ns, self._park = waitpid, now_ns, park
        self._recorder = recorder
        self._refusal = None
        self._status = None
        self.raw_result = None
        self._last_ns = None
        self._busy = False
        self._refusal_recorded = False
        self.refusal_recorder_error = None

    @property
    def pid(self):
        return self._pid

    @property
    def returncode(self):
        return self._status

    def _fail(self, reason):
        if self._refusal is None:
            self._refusal = CustodyError(reason)
        self._record_refusal()
        raise self._refusal

    def _record_refusal(self):
        if self._refusal_recorded:
            return
        self._refusal_recorded = True
        try:
            self._recorder('native-wait-refusal', {'pid': self.pid, 'raw': self.raw_result,
                           'returncode': self._status, 'reason': str(self._refusal),
                           'native_error': getattr(self, 'native_error', None)})
        except BaseException as exc:
            if not isinstance(exc, Exception):
                self._refusal = exc
                raise
            self.refusal_recorder_error = type(exc).__name__[:128]

    def _caught(self, exc, reason):
        if not isinstance(exc, Exception):
            self._refusal = exc
            raise exc
        self._fail(reason)

    def _clock(self):
        try:
            value = self._now_ns()
        except BaseException as exc:
            self._caught(exc, 'native wait clock')
        if type(value) is not int or value < 0 or (self._last_ns is not None and value < self._last_ns):
            self._fail('native wait clock')
        self._last_ns = value
        return value

    def poll(self):
        if self._refusal is not None:
            raise self._refusal
        if self._busy:
            self._fail('native wait concurrent call')
        if (type(self.original.pid) is not int or self.original.pid != self.pid
                or self.original.stdin is not self.stdin or self.original.stdout is not self.stdout
                or self.original.stderr is not self.stderr):
            self._fail('native original changed')
        if self._status is not None:
            return self._status
        if self.original.returncode is not None:
            self._fail('native unowned status')
        self._busy = True
        try:
            try:
                raw = self._waitpid(self.pid, os.WNOHANG)
            except BaseException as exc:
                self.native_error = {'type': type(exc).__name__, 'errno': getattr(exc, 'errno', None)}
                self._caught(exc, 'native wait refused')
            self.raw_result = raw
            if (type(raw) is not tuple or len(raw) != 2
                    or any(type(x) is not int for x in raw)):
                self._fail('native wait malformed result')
            pid, status = raw
            if raw == (0, 0):
                result = None
            elif pid == self.pid and 0 <= status <= 65535 and (
                    (os.WIFEXITED(status) and status & 255 == 0)
                    or (os.WIFSIGNALED(status) and status & 65280 == 0
                        and 0 < os.WTERMSIG(status) < signal.NSIG)):
                result = os.waitstatus_to_exitcode(status)
                self._status = result
                try:
                    self.original.returncode = result
                except BaseException as exc:
                    self._caught(exc, 'native returncode assignment')
            else:
                self._fail('native wait unconfirmed reap')
            if result is not None:
                try:
                    self._recorder('native-wait', {'pid': self.pid, 'raw': raw, 'returncode': result})
                except BaseException as exc:
                    self._caught(exc, 'native wait receipt')
            return result
        except BaseException as exc:
            if not isinstance(exc, Exception):
                self._refusal = exc
                raise
            if self._refusal is None:
                self._refusal = CustodyError('native wait failure')
            self._record_refusal()
            raise self._refusal
        finally:
            self._busy = False

    def wait(self, timeout):
        if self._refusal is not None:
            raise self._refusal
        if type(timeout) not in (int, float) or timeout < 0:
            self._fail('native wait timeout')
        try:
            valid = math.isfinite(timeout)
        except (OverflowError, ValueError):
            valid = False
        if not valid:
            self._fail('native wait timeout')
        start = self._clock()
        whole = int(timeout)
        fraction = timeout - whole
        deadline = start + whole * 1_000_000_000 + int(fraction * 1_000_000_000)
        while True:
            result = self.poll()
            if result is not None:
                return result
            now = self._clock()
            if timeout == 0 or now >= deadline:
                raise subprocess.TimeoutExpired('original-child', timeout)
            try:
                self._park(min(0.05, (deadline - now) / 1_000_000_000))
            except BaseException as exc:
                self._caught(exc, 'native wait park')
