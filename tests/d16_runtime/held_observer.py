"""Injected, no-action transport for an already owned original observer child."""
import math
import os
import re
import uuid
from .policy import CustodyError, Identity


class HeldObserver:
    FRAME_CAP = 8192
    OUTPUT_CAP = 1024 * 1024
    ROLES = frozenset(('owner', 'writer', 'fake'))

    def __init__(self, child, *, read, write, clock, pause, spawned_at, deadline, close_stdin=None):
        # The caller owns the original child even if construction refuses.
        # These object checks do not establish kernel handle provenance.
        self.child = child
        self.close_stdin = close_stdin
        if (len({id(child.stdin), id(child.stdout), id(child.stderr)}) != 3
                or any(x is None for x in (child.stdin, child.stdout, child.stderr))
                or not 0 <= spawned_at <= clock() < deadline <= spawned_at + 295):
            raise CustodyError('observer ownership or deadline bounds')
        self.read, self.write, self._clock, self.pause = read, write, clock, pause
        self._deadline, self._last_time = deadline, spawned_at
        self.raw_stdout, self.raw_stderr = bytearray(), bytearray()
        self.output_bytes = self.requests = 0
        self.capture_complete = True
        self.errors, self.exchanges, self.canonical_frames = [], [], []
        self.pending_helpers, self.roles = set(), {}
        self.stdout_eof = self.stderr_eof = False
        self.wait_result = self.early_exit_result = None
        self.close_attempted = self.stdin_closed = self.sealed = False
        self._buffer, self._replies = bytearray(), []
        self._stage, self._first, self._disabled = 0, True, False

    @property
    def deadline(self):
        return self._deadline

    def clock(self):
        now = self._clock()
        if not math.isfinite(now) or now < self._last_time:
            self._error('observer monotonic clock invalid')
            raise CustodyError('observer monotonic clock invalid; preserve')
        self._last_time = now
        return now

    def _error(self, message):
        if message not in self.errors:
            self.errors.append(message)
        self._disabled = True

    @staticmethod
    def _number(value, *, minimum=0, maximum=2147483647):
        if type(value) is not int or not minimum <= value <= maximum:
            raise CustodyError('observer decimal bounds')
        return str(value)

    def _line(self, line):
        if len(line) + 1 > self.FRAME_CAP:
            self._error('observer frame cap')
            return
        if self._stage == 0 and line == b'':
            self._stage = 1
        elif self._stage == 1 and line == b'running 1 test':
            self._stage = 2
        elif self._stage == 2:
            prefix = b'test d16_observer_server ... '
            if self._first and line.startswith(prefix):
                line = line[len(prefix):]
                self._first = False
            elif self._first:
                self._first = False
            if line.startswith(b'D16/1 '):
                self.canonical_frames.append(line + b'\n')
                self._replies.append(line[6:])
                pending = re.fullmatch(rb'refused pending-helper ([1-9][0-9]*)', line[6:])
                if pending:
                    if len(pending[1]) > 10:
                        self._error('pending helper PID bounds')
                    else:
                        try:
                            self.pending_helpers.add(int(self._number(int(pending[1]), minimum=2)))
                        except (ValueError, CustodyError):
                            self._error('pending helper PID bounds')
            elif line == b'ok' and self.close_attempted:
                self._stage = 3
            else:
                self._error('unexpected observer frame')
        elif self._stage == 3 and line == b'':
            self._stage = 4
        elif self._stage == 4 and re.fullmatch(
                rb'test result: ok\. 1 passed; 0 failed; 0 ignored; 0 measured; (0|[1-9][0-9]*) filtered out; finished in (0|[1-9][0-9]*)\.[0-9]{2}s', line):
            self._stage = 5
        elif self._stage == 5 and line == b'':
            self._stage = 6
        else:
            self._error('unexpected libtest framing')

    def _drain(self):
        progress = False
        for name in ('stdout', 'stderr'):
            if getattr(self, name + '_eof'):
                continue
            try:
                chunk = self.read(getattr(self.child, name), 4096)
            except BlockingIOError:
                continue
            except Exception:
                self.capture_complete = False
                self._error(name + ' read failed')
                continue
            if not isinstance(chunk, bytes):
                self.capture_complete = False
                self._error(name + ' nonbinary read')
                continue
            if not chunk:
                setattr(self, name + '_eof', True)
                if name == 'stdout' and self._buffer:
                    self._error('unterminated stdout frame')
                progress = True
                continue
            progress = True
            retained = max(0, self.OUTPUT_CAP - self.output_bytes)
            self.output_bytes += len(chunk)
            getattr(self, 'raw_' + name).extend(chunk[:retained])
            if len(chunk) > retained:
                self.capture_complete = False
                self._error('observer total output cap')
            if name == 'stderr':
                self._error('observer stderr')
            elif self.capture_complete:
                self._buffer.extend(chunk)
                while b'\n' in self._buffer:
                    line, _, rest = self._buffer.partition(b'\n')
                    self._buffer = bytearray(rest)
                    self._line(bytes(line))
                if len(self._buffer) >= self.FRAME_CAP:
                    self._error('observer frame cap')
                    self.capture_complete = False
        return progress

    def _early_exit(self):
        try:
            result = self.child.poll()
            if result is not None:
                self.early_exit_result = result
                self._error('original exit before cooperative close')
        except Exception:
            self._error('original poll unavailable')

    def _preflight_drain(self):
        # Drain both streams fairly until their current nonblocking quiescence.
        # No reply, including a fragmented reply, belongs before a new request.
        while self.clock() < self.deadline:
            progress = self._drain()
            if (self._disabled or self._replies or self.stdout_eof or self.stderr_eof
                    or not progress):
                break
        if self._buffer:
            permitted = {0: b'\n', 1: b'running 1 test\n'}
            expected = permitted.get(self._stage)
            if self._stage == 2 and self._first:
                expected = b'test d16_observer_server ... '
            if expected is None or not expected.startswith(bytes(self._buffer)):
                self._error('unsolicited partial observer frame')

    def _exchange(self, command, *, timeout=2):
        if self.requests >= 511:
            raise CustodyError('observer local request budget')
        if (not isinstance(command, str) or not command.isascii()
                or any(ord(c) < 32 or ord(c) > 126 for c in command)
                or command.split(' ', 1)[0] not in ('sample', 'register', 'seal', 'observe')):
            raise CustodyError('observer no-action vocabulary')
        data = command.encode('ascii') + b'\n'
        if len(data) > self.FRAME_CAP or self.clock() >= self.deadline:
            raise CustodyError('observer local frame or deadline budget')
        self._preflight_drain()
        self._early_exit()
        if self._replies:
            self._error('unsolicited observer reply')
        if any(getattr(stream, 'closed', False)
               for stream in (self.child.stdin, self.child.stdout, self.child.stderr)):
            self._error('observer stream already closed')
        # EOF is an actual read-zero fact, not readiness or child exit.
        # A closed output stream cannot support another protocol exchange.
        if self._disabled or self.close_attempted or self.stdout_eof or self.stderr_eof:
            raise CustodyError('observer transport unresolved; preserve')
        started = self.clock()
        if started >= self.deadline:
            raise CustodyError('observer local deadline budget')
        self.requests += 1
        record = dict(request=data, reply=None, started=started, finished=None)
        self.exchanges.append(record)
        try:
            if self.write(self.child.stdin, data) != len(data):
                raise CustodyError('short observer write')
        except Exception as exc:
            self._error('observer delivery unresolved')
            raise CustodyError('observer delivery unresolved; preserve') from exc
        until = min(self.deadline, started + timeout)
        while self.clock() < until:
            self._drain()
            self._early_exit()
            if self.clock() >= until:
                break
            if self._replies:
                reply = self._replies.pop(0)
                record.update(reply=b'D16/1 ' + reply + b'\n', finished=self.clock())
                if self._replies:
                    self._error('duplicate observer reply')
                if reply.startswith(b'refused'):
                    self._error('observer refusal')
                if self._disabled:
                    raise CustodyError('observer response unresolved; preserve')
                return reply.decode('ascii', errors='strict')
            if self._disabled or self.stdout_eof:
                break
            self.pause(min(.01, max(0, until - self.clock())))
        self._error('observer request incomplete')
        raise CustodyError('observer request incomplete; preserve')

    def _validated(self, command, expected=None, *, timeout=2):
        try:
            reply = self._exchange(command, timeout=timeout)
            if expected is not None and reply != expected:
                self._error('observer ACK mismatch')
                raise CustodyError('observer ACK mismatch')
            return reply
        except (UnicodeError, ValueError) as exc:
            self._error('observer reply encoding')
            raise CustodyError('observer reply encoding') from exc

    def sample(self, pid):
        command = 'sample ' + self._number(pid, minimum=2)
        reply = self._validated(command)
        try:
            fields = reply.split(' ')
            if len(fields) != 10 or fields[0] != 'sample' or fields[8] not in ('0', '1'):
                raise ValueError('sample framing')
            numbers = [int(fields[i]) for i in (1, 2, 3, 5, 6, 7)]
            for i, number in zip((1, 2, 3, 5, 6, 7), numbers):
                maximum = 2**63 - 1 if i == 2 else (999999 if i == 3 else 2147483647)
                minimum = 2 if i == 1 else (1 if i in (2, 6, 7) else 0)
                if self._number(number, minimum=minimum, maximum=maximum) != fields[i]:
                    raise ValueError('sample decimal')
            identity = Identity(*numbers[:3], fields[4])
            if identity.pid != pid or str(uuid.UUID(fields[4])) != fields[4]:
                raise ValueError('sample identity')
            path = os.fsdecode(bytes.fromhex(fields[9]))
            if os.fsencode(path).hex() != fields[9] or not os.path.isabs(path) or '\0' in path:
                raise ValueError('sample path')
            return dict(identity=identity, ppid=numbers[3], pgid=numbers[4],
                        session=numbers[5], zombie=fields[8] == '1', path=path)
        except (ValueError, CustodyError) as exc:
            self._error('sample validation')
            raise CustodyError('sample validation') from exc

    def register(self, role, identity, path):
        if (type(role) is not str or role not in self.ROLES or role in self.roles or self.sealed
                or not isinstance(identity, Identity) or identity.pid in self.roles.values()
                or not isinstance(path, str) or not os.path.isabs(path) or '\0' in path):
            raise CustodyError('observer registration bounds')
        if str(uuid.UUID(identity.boot_uuid)) != identity.boot_uuid:
            raise CustodyError('observer canonical boot')
        fields = (role, self._number(identity.pid, minimum=2),
                  self._number(identity.start_seconds, minimum=1, maximum=2**63 - 1),
                  self._number(identity.start_microseconds, maximum=999999),
                  identity.boot_uuid, os.fsencode(path).hex())
        reply = self._validated('register ' + ' '.join(fields), 'registered')
        self.roles[role] = identity.pid
        return reply

    def seal(self):
        if self.sealed or set(self.roles) != self.ROLES:
            raise CustodyError('observer seal bounds')
        reply = self._validated('seal', 'sealed', timeout=10)
        self.sealed = True
        return reply

    def observe(self, role):
        if not self.sealed or type(role) is not str or role not in self.ROLES:
            raise CustodyError('observer observation bounds')
        reply = self._validated('observe ' + role)
        allowed = ('Matching', 'Exited', 'Dead', 'Mismatch', 'Unknown')
        if reply not in tuple('observation ' + value for value in allowed):
            self._error('observer observation vocabulary')
            raise CustodyError('observer observation vocabulary')
        return reply[12:].lower()

    def close(self):
        if not self.close_attempted:
            self._early_exit()
            self.close_attempted = True
            try:
                if self.close_stdin is None:
                    self.child.stdin.close()
                else:
                    self.close_stdin()
                self.stdin_closed = True
            except Exception:
                self._error('observer stdin close unresolved')
        while self.clock() < self.deadline and not (self.stdout_eof and self.stderr_eof):
            if not self._drain():
                self.pause(min(.01, max(0, self.deadline - self.clock())))
        if self.stdout_eof and self.stderr_eof and self.wait_result is None:
            try:
                self.wait_result = self.child.wait(timeout=max(0, self.deadline - self.clock()))
            except Exception:
                self._error('original wait unresolved')
        if self.clock() >= self.deadline:
            self._error('observer settlement deadline exhausted')
        if self._replies:
            self._error('unsolicited observer reply at close')
        if (self.errors or not self.capture_complete or not self.stdin_closed
                or not self.stdout_eof or not self.stderr_eof or self.wait_result != 0
                or self._stage != 6 or self.raw_stderr or self.pending_helpers):
            raise CustodyError('observer settlement unresolved; preserve')
        return self.wait_result
