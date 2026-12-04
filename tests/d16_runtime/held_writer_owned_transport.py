"""Injected original-child acquisition and bounded capture; no selected effects."""
import selectors

from .held_writer_native_wait import NativeWait
from .policy import CustodyError


class OwnedCapture:
    """Single acquisition/drain owner. Refusal retains originals and partial bytes.

    ``retain`` must retain the raw original before returning. If Popen or retain
    raises, ``unknown_acquisition`` records that acquisition cannot be closed.
    Selector keys expose the registered stream label through ``key.data``.
    All adapters are supplied explicitly; importing this module selects none.
    """

    def __init__(self, *, popen, original_type, retain, unknown_acquisition,
                 native_wait_factory, selector_factory, set_nonblocking,
                 raw_read, now_ns, park, pipe_token, max_stream_bytes,
                 read_size, selection_quantum_ns, proof_timing=False):
        if type(proof_timing) is not bool:
            raise CustodyError('capture proof timing option')
        self._proof_timing = proof_timing
        self.stdout_eof_ns = self.stderr_eof_ns = None
        self.reap_before_ns = self.reap_after_ns = None
        self.timing_refusal = None
        self._eof_observed = {}
        self._terminal_observed = None
        for value in (max_stream_bytes, read_size, selection_quantum_ns):
            if type(value) is not int or value <= 0:
                raise CustodyError('capture adapter bounds')
        if read_size > max_stream_bytes:
            raise CustodyError('capture read bound')
        self._popen, self._type = popen, original_type
        self._retain, self._unknown = retain, unknown_acquisition
        self._wait_factory, self._selector_factory = native_wait_factory, selector_factory
        self._nonblocking, self._read, self._now = set_nonblocking, raw_read, now_ns
        self._park = park
        self._pipe = pipe_token
        self._ceiling, self._read_size = max_stream_bytes, read_size
        self._quantum = selection_quantum_ns
        self.original = self.native_wait = self.selector = None
        self.captured = {'stdout': bytearray(), 'stderr': bytearray()}
        self.eof = {'stdout': False, 'stderr': False}
        self.acquisition = 'not-attempted'
        self.acquisition_error = self.acquisition_closure_error = None
        self.settled = False
        self.returncode = None
        self.raw_wait_result = self.observed_returncode = None
        self.refusal = None
        self._last_ns = None
        self._started = self._drained = False
        self._turn = 0

    def _fail(self, reason):
        if self.refusal is None:
            self.refusal = CustodyError(reason)
        raise self.refusal

    def _latch(self, exc):
        if self.refusal is None:
            self.refusal = exc if not isinstance(exc, Exception) else CustodyError(str(exc))
        raise self.refusal

    def _clock(self):
        value = self._now()
        if (type(value) is not int or value < 0
                or (self._last_ns is not None and value < self._last_ns)):
            self._fail('capture clock')
        self._last_ns = value
        return value

    def _remaining(self, *, terminal_after=False):
        value = self._clock()
        if terminal_after and self._proof_timing:
            self.reap_after_ns = value
            self._terminal_observed = (self.reap_before_ns, value, self.raw_wait_result,
                                       self.observed_returncode)
        remaining = self._deadline - value
        if remaining <= 0:
            self._fail('capture deadline exhausted')
        return remaining

    def spawn(self, argv, *, cwd, env, stdin, stdin_policy,
              deadline_ns, stdout_cap, stderr_cap):
        """Acquire once with an explicit inherited or non-terminal stdin source.

        ``stdin_policy`` is ``inherited`` with stdin=None, or ``nonterminal``
        with an explicitly supplied source. Role/path authority belongs to the
        later composition; this transport does not choose executable or roles.
        """
        if self.refusal is not None:
            raise self.refusal
        if self._started:
            self._fail('capture acquisition already attempted')
        self._started = True
        try:
            self._validate(stdin, stdin_policy, deadline_ns, stdout_cap, stderr_cap)
            self._deadline = deadline_ns
            self._caps = {'stdout': stdout_cap, 'stderr': stderr_cap}
            self._remaining()
            self._acquire(argv, cwd, env, stdin)
            self._setup()
            return self
        except BaseException as exc:
            self._latch(exc)

    def _validate(self, stdin, policy, deadline, stdout_cap, stderr_cap):
        if (policy not in ('inherited', 'nonterminal')
                or (policy == 'inherited' and stdin is not None)
                or (policy == 'nonterminal' and stdin is None)):
            self._fail('capture stdin policy')
        if type(deadline) is not int or deadline <= 0:
            self._fail('capture absolute deadline')
        for cap in (stdout_cap, stderr_cap):
            if type(cap) is not int or not 0 < cap <= self._ceiling:
                self._fail('capture stream cap')

    def _acquire(self, argv, cwd, env, stdin):
        self.acquisition = 'unknown'
        try:
            self.original = self._popen(argv, cwd=cwd, env=env, stdin=stdin,
                                        stdout=self._pipe, stderr=self._pipe,
                                        close_fds=True, pass_fds=(), bufsize=0,
                                        restore_signals=True)
            self._retain(self.original)
        except BaseException as exc:
            self.acquisition_error = exc
            # Even a Popen exception may follow creation of an original child.
            # Never infer pre-effect refusal from the absence of a returned handle.
            try:
                self._unknown(self.original)
            except BaseException as closure_error:
                self.acquisition_closure_error = closure_error
            raise
        self.acquisition = 'retained'

    def _setup(self):
        if type(self.original) is not self._type:
            self._fail('capture original type')
        self.native_wait = self._wait_factory(self.original)
        if (type(self.native_wait) is not NativeWait
                or self.native_wait.original is not self.original
                or self.native_wait.raw_result is not None
                or self.native_wait.returncode is not None
                or self.original.returncode is not None
                or self.native_wait._refusal is not None
                or self.native_wait._busy):
            self._fail('capture matching original wait')
        self._check_binding()
        self._streams = {'stdout': self.original.stdout, 'stderr': self.original.stderr}
        if (any(stream is None for stream in self._streams.values())
                or self.original.stdout is self.original.stderr):
            self._fail('capture independent streams')
        self.selector = self._selector_factory()
        for label, stream in self._streams.items():
            self._remaining()
            self._nonblocking(stream)
            self.selector.register(stream, selectors.EVENT_READ, label)

    def _check_binding(self):
        waiter, original = self.native_wait, self.original
        if (type(original.pid) is not int or original.pid != waiter.pid
                or original.stdin is not waiter.stdin
                or original.stdout is not waiter.stdout
                or original.stderr is not waiter.stderr):
            self._fail('capture original binding changed')

    def drain(self):
        """Drain once, then use the sole original native waiter within the budget.

        EOF streams are unregistered, never closed here. A refused/expired drain
        cannot be restarted and cannot perform a later poll or second wait.
        """
        if self.refusal is not None:
            raise self.refusal
        if not self._started or self.native_wait is None or self._drained:
            self._fail('capture drain state')
        self._drained = True
        try:
            while not all(self.eof.values()):
                remaining = self._remaining()
                events = self.selector.select(min(remaining, self._quantum) / 1_000_000_000)
                self._service(events)
            self._check_binding()
            return self._settle()
        except BaseException as exc:
            self._latch(exc)

    def _settle(self):
        while True:
            self._check_binding()
            self._remaining()
            before = self._last_ns
            try:
                result = self.native_wait.poll()
            finally:
                # NativeWait may have reaped before its recorder refused. Keep
                # the observation without treating it as verified settlement.
                self.raw_wait_result = self.native_wait.raw_result
                self.observed_returncode = self.native_wait.returncode
                if self._proof_timing and self.observed_returncode is not None:
                    self.reap_before_ns = before
            remaining = self._remaining(terminal_after=result is not None)
            if result is not None:
                if type(result) is not int or self.native_wait.returncode != result:
                    self._fail('capture unconfirmed native settlement')
                self.returncode = result
                self.settled = True
                return result
            self._park(min(remaining, self._quantum) / 1_000_000_000)

    def _service(self, events):
        self._check_binding()
        ready = set()
        for key, _mask in events:
            label = key.data
            if (label not in self._streams or self.eof[label]
                    or key.fileobj is not self._streams[label]):
                self._fail('capture selector identity')
            ready.add(label)
        labels = ('stdout', 'stderr') if self._turn % 2 == 0 else ('stderr', 'stdout')
        self._turn += 1
        for label in labels:
            if label in ready:
                self._remaining()
                self._read_one(label)

    def _read_one(self, label):
        # Read one byte beyond the remaining cap to detect overflow without
        # accumulating beyond it. Each stream receives one read per ready turn.
        size = min(self._read_size, self._caps[label] - len(self.captured[label]) + 1)
        try:
            data = self._read(self._streams[label], size)
        except BlockingIOError:
            return
        if data is None:
            return
        if type(data) is not bytes or len(data) > size:
            self._fail('capture malformed raw read')
        if data == b'':
            self.eof[label] = True
            if self._proof_timing:
                self._eof_clock(label)
            self.selector.unregister(self._streams[label])
            return
        remaining = self._caps[label] - len(self.captured[label])
        self.captured[label].extend(data[:remaining])
        if len(data) > remaining:
            self._fail('capture stream cap exceeded')

    def _eof_clock(self, label):
        try:
            value = self._now()
            if (type(value) is not int or not 0 < value <= 2**63 - 1
                    or (self._last_ns is not None and value < self._last_ns)):
                raise CustodyError('capture proof clock')
        except Exception as exc:
            if self.timing_refusal is None:
                self.timing_refusal = CustodyError(str(exc))
            return
        self._last_ns = value
        self._eof_observed[label] = value
        setattr(self, label + '_eof_ns', value)

    def proof_timing(self):
        """Return validated original custody timing; select no native effects."""
        original, waiter = self.original, self.native_wait
        if (not self._proof_timing or not self.settled or self.refusal is not None
                or self.timing_refusal is not None or not all(self.eof.values())
                or type(waiter) is not NativeWait or waiter.original is not original
                or waiter._refusal is not None or waiter._busy):
            raise CustodyError('capture proof custody')
        raw = self.raw_wait_result
        if (type(original.pid) is not int or not 0 < original.pid <= 2**31 - 1
                or original.pid != waiter.pid or original.stdin is not waiter.stdin
                or original.stdout is not waiter.stdout or original.stderr is not waiter.stderr
                or type(raw) is not tuple or len(raw) != 2
                or any(type(value) is not int for value in raw)
                or raw[0] != original.pid or raw != waiter.raw_result
                or type(self.returncode) is not int
                or self.returncode != self.observed_returncode
                or self.returncode != waiter.returncode
                or self.returncode != original.returncode):
            raise CustodyError('capture proof original wait')
        values = (self.stdout_eof_ns, self.stderr_eof_ns,
                  self.reap_before_ns, self.reap_after_ns)
        if (any(type(value) is not int or not 0 < value <= 2**63 - 1 for value in values)
                or not max(values[:2]) < values[2] <= values[3]
                or self._eof_observed != dict(stdout=values[0], stderr=values[1])
                or self._terminal_observed != (values[2], values[3], raw, self.returncode)):
            raise CustodyError('capture proof timing order')
        return dict(stdout_eof_ns=values[0], stderr_eof_ns=values[1],
                    reap_ns=values[2], reap_after_ns=values[3],
                    raw_wait_result=raw, returncode=self.returncode)
