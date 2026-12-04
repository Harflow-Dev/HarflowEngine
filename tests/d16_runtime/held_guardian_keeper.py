"""Injected, single-owner pipe custody for an already-owned guardian.

No operation has an ambient implementation. Callers retain the original child
and pipes; only this keeper may read, close guardian input, or wait that child.
"""
from dataclasses import dataclass
import re

NS = 1_000_000_000
QUANTUM = 50_000_000
READY = re.compile(rb'D16-HELD-READY ([0-9a-f]{32}) ([1-9][0-9]{0,18}) ([0-9a-f]{64})\n')
FINAL = re.compile(rb'D16-HELD-FINAL ([0-9a-f]{32}) ([0-9a-f]{64})\n')


@dataclass(frozen=True)
class Snapshot:
    stdout: bytes
    stderr: bytes
    pending: bytes
    ready_frame: bytes | None
    final_frame: bytes | None
    ready_ns: int | None
    ready_received_ns: int | None
    close_reason: str | None
    close_started_ns: int | None
    close_completed_ns: int | None
    close_error: str | None
    close_error_ns: int | None
    stdout_eof: bool
    stderr_eof: bool
    wait_status: int | None
    faults: tuple[str, ...]
    done: bool  # Evidence loop stopped; this is not original-child settlement.
    clean_ready: bool
    stdout_eof_ns: int | None = None
    stderr_eof_ns: int | None = None
    final_received_ns: int | None = None


class Keeper:
    """Advance with step(); injected reads must be nonblocking and bounded.

    read(pipe, count) returns bytes or None for would-block. wait_child returns
    an integer status or None, never an inferred disposition. park and wait use
    seconds, limited to the remaining deadline and a 50 ms quantum.
    """

    def __init__(self, child, stdin, stdout, stderr, *, nonce,
                 spawn_start_ns, spawn_complete_ns, now_ns, read,
                 close_stdin, wait_child, park, stop_requested):
        if len({id(stdin), id(stdout), id(stderr)}) != 3:
            raise ValueError('original pipes must be distinct')
        self._child, self._stdin = child, stdin
        self._pipes = {'stdout': stdout, 'stderr': stderr}
        self._now, self._read, self._close = now_ns, read, close_stdin
        self._wait, self._park, self._stop = wait_child, park, stop_requested
        self._nonce = nonce.encode('ascii')
        if not re.fullmatch(rb'[0-9a-f]{32}', self._nonce):
            raise ValueError('nonce must be 32 lower-case hexadecimal characters')
        if not self._integer(spawn_start_ns) or not self._integer(spawn_complete_ns):
            raise ValueError('spawn bracket must use nonnegative integer nanoseconds')
        if spawn_start_ns > spawn_complete_ns:
            raise ValueError('spawn bracket reversed')
        self._start, self._birth = spawn_start_ns, spawn_complete_ns
        self._last = spawn_complete_ns
        self._clock_bad = False
        self._out = {'stdout': b'', 'stderr': b''}
        self._eof = {'stdout': False, 'stderr': False}
        self._eof_ns = {'stdout': None, 'stderr': None}
        self._final_received_ns = None
        self._pending = b''
        self._discard_line = False
        self._close_error_ns = None
        self._ready = self._final = None
        self._ready_ns = self._received = None
        self._reason = self._close_start = self._close_end = self._close_error = None
        self._status = None
        self._faults = []
        self._done = self._stepping = False
        self._snapshot = self._freeze()

    @staticmethod
    def _integer(value):
        return type(value) is int and value >= 0

    @property
    def snapshot(self):
        return self._snapshot

    @property
    def close_started(self):
        """One-way witness set before the sole actual stdin close attempt."""
        return self._reason is not None

    def _fault(self, name):
        if name not in self._faults:
            self._faults.append(name)

    def _clock(self):
        if self._clock_bad:
            return None
        try:
            value = self._now()
        except BaseException:
            value = None
        if not self._integer(value) or value < self._last:
            self._fault('clock_invalid')
            self._clock_bad = True
            return None
        self._last = value
        return value

    def _freeze(self):
        return Snapshot(self._out['stdout'], self._out['stderr'], self._pending,
                        self._ready, self._final, self._ready_ns, self._received,
                        self._reason, self._close_start, self._close_end,
                        self._close_error, self._close_error_ns, self._eof['stdout'], self._eof['stderr'],
                        self._status, tuple(self._faults), self._done,
                        self._ready is not None and not self._faults
                        and self._reason is None, self._eof_ns['stdout'],
                        self._eof_ns['stderr'], self._final_received_ns)

    def _attempt_close(self, reason, now):
        if self._reason is not None:
            return
        self._reason, self._close_start = reason, now
        if self._ready_ns is None or reason not in ('requested', 'deadline_after_arm'):
            self._fault('early_close')
        try:
            self._close(self._stdin)
        except BaseException as exc:
            self._close_error = type(exc).__name__
            self._close_error_ns = self._clock()
            self._fault('close_error')
        else:
            self._close_end = self._clock()
        attempt_end = self._close_error_ns if self._close_error else self._close_end
        if now is None or attempt_end is None:
            self._fault('close_timing_unknown')
        if self._ready_ns is not None:
            deadline = self._ready_ns + 70 * NS
            if now is None or now > deadline:
                self._fault('close_started_late')
            if self._close_end is None or self._close_end > deadline:
                self._fault('close_completed_late')
            if self._close_end is not None and self._close_end > self._ready_ns + 90 * NS:
                self._fault('internal_gate_could_expire_first')

    def _check(self):
        now = self._clock()
        if now is None:
            self._attempt_close('clock_invalid', None)
            self._done = True
            return None
        try:
            requested = self._stop()
            if type(requested) is not bool:
                raise ValueError('stop token must return bool')
        except BaseException:
            self._fault('stop_error')
            self._attempt_close('setup_failure', now)
            requested = False
        if requested:
            self._attempt_close('requested', now)
        if self._ready_ns is not None and now >= self._ready_ns + 69_900_000_000:
            self._attempt_close('deadline_after_arm', now)
        elif self._ready_ns is None and now > self._birth + 36 * NS:
            self._fault('no_ready')
            self._attempt_close('no_ready', now)
        if now >= self._birth + 305 * NS:
            self._fault('lifetime_exceeded')
            self._attempt_close('setup_failure', now)
            self._done = True
        return now

    def _line(self, line, received):
        ready, final = READY.fullmatch(line), FINAL.fullmatch(line)
        if ready and ready[1] == self._nonce and self._ready is None and self._final is None:
            stamp = int(ready[2])
            self._ready = line
            if (received is None or not self._start <= stamp <= received
                    or received > self._birth + 36 * NS or self._reason is not None
                    or received >= stamp + 69_900_000_000):
                self._fault('ready_invalid')
                self._attempt_close('malformed', received)
                return
            self._ready_ns, self._received = stamp, received
        elif final and final[1] == self._nonce and self._final is None:
            self._final = line
            self._final_received_ns = received
            if self._reason is None:
                self._fault('early_final')
                self._attempt_close('early_final', received)
        else:
            self._fault('malformed')
            self._attempt_close('malformed', received)

    def _consume(self, name, data, received):
        cap = 16 * 1024 if name == 'stdout' else 64 * 1024
        remaining = cap - len(self._out[name])
        self._out[name] += data[:remaining]
        if len(data) > remaining:
            self._fault(name + '_overflow')
            self._attempt_close('overflow', received)
        if name != 'stdout':
            return
        parts = data.split(b'\n')
        for index, raw in enumerate(parts):
            terminated = index < len(parts) - 1
            part = raw + (b'\n' if terminated else b'')
            if self._discard_line:
                if terminated:
                    self._discard_line = False
                continue
            if len(self._pending) + len(part) > 256:
                self._pending = b''
                self._discard_line = not terminated
                self._fault('line_overflow')
                self._attempt_close('overflow', received)
                continue
            self._pending += part
            if part.endswith(b'\n'):
                line, self._pending = self._pending, b''
                self._line(line, received)

    def _stream(self, name):
        if self._eof[name]:
            return
        try:
            data = self._read(self._pipes[name], 4096)
        except BaseException:
            self._fault(name + '_read_error')
            self._attempt_close('setup_failure', self._clock())
            return
        received = self._clock()
        if data is None:
            return
        if type(data) is not bytes or len(data) > 4096:
            self._fault(name + '_read_invalid')
            self._attempt_close('setup_failure', received)
        elif data:
            self._consume(name, data, received)
        else:
            self._eof[name] = True
            self._eof_ns[name] = received
            if name == 'stdout':
                if self._pending:
                    self._fault('partial_frame_eof')
                if self._final is None:
                    self._fault('missing_final')
                if self._reason is None:
                    self._fault('early_output_eof')
                    self._attempt_close('early_output_eof', received)

    def _timeout(self, now):
        bounds = [QUANTUM, self._birth + 305 * NS - now]
        if self._reason is None:
            target = (self._ready_ns + 69_900_000_000 if self._ready_ns is not None
                      else self._birth + 36 * NS + 1)
            bounds.append(target - now)
        return max(0, min(bounds)) / NS

    def setup_failed(self):
        """Caller reports post-spawn setup failure; the allocated owner closes once."""
        if self._stepping:
            raise RuntimeError('keeper already stepping')
        self._fault('setup_failure')
        self._attempt_close('setup_failure', self._clock())
        self._snapshot = self._freeze()
        return self._snapshot

    def step(self):
        if self._stepping:
            raise RuntimeError('keeper already stepping')
        if self._done:
            return self._snapshot
        self._stepping = True
        try:
            self._turn()
            self._snapshot = self._freeze()
            return self._snapshot
        finally:
            self._stepping = False

    def _turn(self):
        if self._check() is None or self._done:
            return
        for name in ('stdout', 'stderr'):
            self._stream(name)
            if self._check() is None or self._done:
                return
        now = self._check()
        if now is None or self._done:
            return
        try:
            if all(self._eof.values()):
                result = self._wait(self._child, self._timeout(now))
                if type(result) is int:
                    self._status, self._done = result, True
                elif result is not None:
                    self._fault('wait_invalid')
            else:
                self._park(self._timeout(now))
        except BaseException:
            self._fault('scheduler_error')
            self._attempt_close('setup_failure', self._clock())
        self._check()
