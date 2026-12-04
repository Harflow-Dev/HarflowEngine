"""Fake-injected strict build admission probe; no effect adapters are selected."""
from dataclasses import dataclass, replace

from .held_writer_lane import Probe
from .held_writer_owned_transport import OwnedCapture
from .policy import CustodyError


ARGV = ('/usr/bin/pgrep', '-x',
        'cargo|rustc|xcodebuild|swift-build|swift-test|swift-frontend|swift-package')
CWD = '/Users/Shared/Code/Harflow/HarflowEngine'
STDOUT_CAP, STDERR_CAP, PID_CAP = 16384, 4096, 1024


@dataclass(frozen=True)
class ProbeReceipt:
    state: Probe
    pids: tuple
    stdout: bytes
    stderr: bytes
    raw_wait: object
    stdout_eof: bool
    stderr_eof: bool
    settled: bool
    capture: object
    original: object
    native_wait: object
    stdin: object
    stdin_closed: bool
    reason: str
    primary_error: object = None
    secondary_error: object = None
    receipt_error: object = None
    fallback_error: object = None


def parse_result(stdout, stderr, raw_wait, pid, returncode):
    """Admit only canonical C-locale pgrep results with exact native status."""
    if (type(stdout) is not bytes or type(stderr) is not bytes
            or len(stdout) > STDOUT_CAP or len(stderr) > STDERR_CAP
            or stderr or type(pid) is not int or not 0 < pid <= 2**31 - 1
            or type(raw_wait) is not tuple or len(raw_wait) != 2
            or any(type(value) is not int for value in raw_wait)
            or raw_wait[0] != pid or type(returncode) is not int):
        return Probe.UNKNOWN, ()
    if raw_wait == (pid, 0x0100) and returncode == 1 and stdout == b'':
        return Probe.IDLE, ()
    if raw_wait != (pid, 0x0000) or returncode != 0 or not stdout.endswith(b'\n'):
        return Probe.UNKNOWN, ()
    lines = stdout[:-1].split(b'\n')
    if len(lines) > PID_CAP:
        return Probe.UNKNOWN, ()
    pids = []
    for line in lines:
        if (not line or len(line) > 10 or line[:1] == b'0'
                or any(byte < 48 or byte > 57 for byte in line)):
            return Probe.UNKNOWN, ()
        value = int(line)
        if value > 2**31 - 1 or value in pids:
            return Probe.UNKNOWN, ()
        pids.append(value)
    return Probe.BUSY, tuple(pids)


class StrictBuildProbe:
    """One current receipt, archived predecessors, and permanent unknown latch.

    All ports are mandatory injected fakes in this slice. ``open_stdin`` supplies
    an owned non-Terminal source; ``close_stdin`` closes that exact source and
    returns None on success. Capture and stream cleanup belong to their separate
    owner. Audit must retain the complete prior receipt and return exactly True.
    Pending originals survive receipt-construction failures. Arbitrary asynchronous
    interruption between Python bytecodes cannot be made atomic; the conservative
    latch and pending handles are not permission for automatic cleanup or retry.
    """

    def __init__(self, *, capture_factory, open_stdin, close_stdin, audit,
                 now_ns, budget_ns):
        if type(budget_ns) is not int or budget_ns <= 0:
            raise CustodyError('probe budget')
        self._factory, self._open, self._close = capture_factory, open_stdin, close_stdin
        self._audit, self._now, self._budget = audit, now_ns, budget_ns
        self.current = None
        self.settled_sample_count = 0
        self._unknown = self._busy = False
        self._last_ns = None
        self.pending_capture = self.pending_stdin = None
        self.pending_primary_error = self.pending_secondary_error = None
        self.pending_receipt_error = self.pending_fallback_error = None
        self.pending_prior = None

    def _deadline(self):
        now = self._now()
        if (type(now) is not int or now < 0
                or (self._last_ns is not None and now < self._last_ns)):
            raise CustodyError('probe clock')
        self._last_ns = now
        return now + self._budget

    def _interrupt(self):
        for error in (self.pending_primary_error, self.pending_secondary_error,
                      self.pending_receipt_error, self.pending_fallback_error):
            if error is not None and not isinstance(error, Exception):
                raise error

    def _audit_prior(self):
        reason = 'audit-unconfirmed'
        try:
            if self._audit(self.current) is True:
                return True
        except BaseException as exc:
            self.pending_primary_error = exc
            reason = 'audit-' + type(exc).__name__[:128]
        try:
            self.current = replace(self.current, state=Probe.UNKNOWN, pids=(),
                                   reason=reason, primary_error=self.pending_primary_error,
                                   secondary_error=None)
        except BaseException as exc:
            self.pending_receipt_error = exc
            self.current = None
        self._interrupt()
        return False

    def sample(self):
        if self._busy:
            raise CustodyError('probe concurrent sample')
        if self._unknown:
            return self.current
        self._busy = True
        self._unknown = True
        self.pending_prior = self.current
        try:
            if self.current is not None and not self._audit_prior():
                return self.current
            return self._sample_new()
        finally:
            self._busy = False

    def _sample_new(self):
        capture = stdin = None
        closed = False
        try:
            deadline = self._deadline()
            capture = self._factory()
            self.pending_capture = capture
            self._fresh(capture)
            stdin = self._open()
            self.pending_stdin = stdin
            if stdin is None:
                raise CustodyError('probe explicit stdin unavailable')
            try:
                capture.spawn(ARGV, cwd=CWD, env={'LC_ALL': 'C'}, stdin=stdin,
                              stdin_policy='nonterminal', deadline_ns=deadline,
                              stdout_cap=STDOUT_CAP, stderr_cap=STDERR_CAP)
            except BaseException as exc:
                self.pending_primary_error = exc
            try:
                if self._close(stdin) is not None:
                    raise CustodyError('probe stdin close unconfirmed')
                closed = True
            except BaseException as exc:
                if self.pending_primary_error is None:
                    self.pending_primary_error = exc
                else:
                    self.pending_secondary_error = exc
            if self.pending_primary_error is None:
                capture.drain()
        except BaseException as exc:
            if self.pending_primary_error is None:
                self.pending_primary_error = exc
            else:
                self.pending_secondary_error = exc
        return self._commit_receipt(capture, stdin, closed)

    def _commit_receipt(self, capture, stdin, closed):
        self.current = None
        primary, secondary = self.pending_primary_error, self.pending_secondary_error
        reason = type(primary).__name__[:128] if primary is not None else ''
        try:
            receipt = replace(self._receipt(capture, stdin, closed, reason),
                              primary_error=primary, secondary_error=secondary)
        except BaseException as exc:
            self.pending_receipt_error = exc
            receipt = self._fallback(capture, stdin, closed)
        if receipt is not None:
            self.current = receipt
            if receipt.settled:
                self.settled_sample_count += 1
            if receipt.state is not Probe.UNKNOWN:
                self.pending_capture = self.pending_stdin = self.pending_prior = None
                self._unknown = False
        self._interrupt()
        return self.current

    def _fallback(self, capture, stdin, closed):
        try:
            valid = type(capture) is OwnedCapture
            return ProbeReceipt(Probe.UNKNOWN, (), b'', b'', None, False, False,
                                False, capture, capture.original if valid else None,
                                capture.native_wait if valid else None, stdin, closed,
                                'receipt-unavailable', self.pending_primary_error,
                                self.pending_secondary_error, self.pending_receipt_error)
        except BaseException as exc:
            self.pending_fallback_error = exc
            return None

    def _fresh(self, capture):
        if (type(capture) is not OwnedCapture or capture._started or capture._drained
                or capture.original is not None or capture.native_wait is not None
                or capture.refusal is not None or capture.acquisition != 'not-attempted'
                or capture.settled or capture.raw_wait_result is not None
                or capture.returncode is not None or capture.selector is not None
                or capture.captured != {'stdout': bytearray(), 'stderr': bytearray()}
                or capture.eof != {'stdout': False, 'stderr': False}):
            raise CustodyError('probe fresh capture required')

    def _receipt(self, capture, stdin, closed, reason):
        valid = type(capture) is OwnedCapture
        original = capture.original if valid else None
        stdout = bytes(capture.captured['stdout'])[:STDOUT_CAP] if valid else b''
        stderr = bytes(capture.captured['stderr'])[:STDERR_CAP] if valid else b''
        raw = capture.raw_wait_result if valid else None
        eof_out = valid and capture.eof['stdout'] is True
        eof_err = valid and capture.eof['stderr'] is True
        settled = valid and capture.settled is True
        state, pids = Probe.UNKNOWN, ()
        if (not reason and closed and settled and eof_out and eof_err
                and capture.refusal is None and original is not None
                and capture.native_wait is not None
                and capture.native_wait.original is original
                and capture.native_wait.raw_result == raw
                and capture.native_wait.returncode == capture.returncode
                and original.returncode == capture.returncode):
            state, pids = parse_result(stdout, stderr, raw, original.pid, capture.returncode)
        return ProbeReceipt(state, pids, stdout, stderr, raw, eof_out, eof_err,
                            settled, capture, original, capture.native_wait if valid else None,
                            stdin, closed, reason)
