"""Injected system handoff for the original guardian's sole pipe/wait owner.

This module supplies no ambient effects and never spawns or signals a process.
The outer supervisor retains the original child and pipes even if construction
raises; after construction it also retains the adapter on setup refusal.
"""
from dataclasses import dataclass
from os import WNOHANG

from .held_guardian_keeper import Keeper


@dataclass(frozen=True)
class WaitRefusal:
    category: str
    error_type: str | None = None
    errno: int | None = None
    pid: int | None = None
    status: int | None = None
    matching_reap: bool = False


class Adapter:
    """Own an existing unbuffered child using explicitly supplied effects.

    thread_factory accepts target= and returns a startable thread. lock is a
    context manager; event supplies set/is_set/wait. Only the selected worker or
    fallback may advance Keeper. start() is called once by the outer supervisor.
    """

    def __init__(self, child, *, nonce, spawn_start_ns, spawn_complete_ns,
                 now_ns, read, set_blocking, waitpid, waitstatus_to_exitcode,
                 wnohang, thread_factory, lock, event, sleep):
        self.child = child
        self._pid = getattr(child, 'pid', None)
        if type(self._pid) is not int or not 0 < self._pid <= 2**31 - 1:
            raise ValueError('original pid must be a positive Darwin pid')
        if type(wnohang) is not int or wnohang != WNOHANG:
            raise ValueError('native WNOHANG required')
        self._wait_refusal = None
        self._refusal_reported = False
        self.stdin = getattr(child, 'stdin', None)
        self.stdout = getattr(child, 'stdout', None)
        self.stderr = getattr(child, 'stderr', None)
        self._lock, self._event, self._sleep = lock, event, sleep
        self._read, self._configure = read, set_blocking
        self._waitpid, self._decode = waitpid, waitstatus_to_exitcode
        self._wnohang, self._thread_factory = wnohang, thread_factory
        self._owner = self._thread = None
        self._started = self._wait_refused = self._wait_completed = False
        self.setup_error = None
        streams = (self.stdin, self.stdout, self.stderr)
        if any(pipe is None for pipe in streams) or len({id(p) for p in streams}) != 3:
            raise ValueError('original pipes must be present and distinct')
        fds = tuple(pipe.fileno() for pipe in streams)
        if any(type(fd) is not int or fd < 0 for fd in fds) or len(set(fds)) != 3:
            raise ValueError('original descriptors must be nonnegative and distinct')
        self._fds = {id(pipe): fd for pipe, fd in zip(streams, fds)}
        self._keeper = Keeper(
            child, *streams, nonce=nonce, spawn_start_ns=spawn_start_ns,
            spawn_complete_ns=spawn_complete_ns, now_ns=now_ns,
            read=self._read_pipe, close_stdin=lambda pipe: pipe.close(),
            wait_child=self._wait_child, park=self._park,
            stop_requested=event.is_set)

    @property
    def wait_refusal(self):
        return self._wait_refusal

    @property
    def snapshot(self):
        return self._keeper.snapshot

    @property
    def close_started(self):
        return self._keeper.close_started

    @property
    def owner(self):
        with self._lock:
            return self._owner

    def request_stop(self):
        self._event.set()

    def _claim(self, owner):
        with self._lock:
            if self._owner is not None:
                return False
            self._owner = owner
            return True

    def _read_pipe(self, pipe, count):
        try:
            return self._read(self._fds[id(pipe)], min(count, 4096))
        except BlockingIOError:
            return None

    def _park(self, seconds):
        if self._event.is_set():
            self._sleep(seconds)
        else:
            self._event.wait(seconds)

    @staticmethod
    def _bounded_int(value):
        return value if type(value) is int and -(2**63) <= value < 2**63 else None

    def _refuse(self, category, *, exc=None, pid=None, status=None, matching=False):
        self._wait_refused = True
        self._wait_refusal = WaitRefusal(
            category, type(exc).__name__[:64] if exc is not None else None,
            self._bounded_int(getattr(exc, 'errno', None)),
            self._bounded_int(pid), self._bounded_int(status), matching)

    def _native_wait(self):
        try:
            reply = self._waitpid(self._pid, self._wnohang)
        except BaseException as exc:
            self._refuse('native_error', exc=exc)
            return None
        if type(reply) is not tuple or len(reply) != 2:
            self._refuse('malformed_reply')
            return None
        pid, status = reply
        if type(pid) is not int or type(status) is not int:
            self._refuse('malformed_fields')
        elif pid == 0 and status == 0:
            return None
        elif pid != self._pid:
            self._refuse('wrong_pid', pid=pid, status=status)
        elif not 0 <= status <= 65535:
            self._refuse('status_range', pid=pid, status=status, matching=True)
        else:
            return self._decode_reaped(status)
        return None

    def _decode_reaped(self, status):
        try:
            code = self._decode(status)
            if type(code) is not int or not -127 <= code <= 255:
                raise ValueError('invalid decoded status')
        except BaseException as exc:
            self._refuse('decode', exc=exc, pid=self._pid, status=status, matching=True)
            return None
        try:
            self.child.returncode = code
        except BaseException as exc:
            self._refuse('returncode', exc=exc, pid=self._pid, status=status, matching=True)
            return None
        self._wait_completed = True
        return code

    def _wait_child(self, child, seconds):
        if not self._wait_refused and not self._wait_completed:
            result = self._native_wait()
            if self._wait_completed:
                return result
        self._park(seconds)
        if self._wait_refused and not self._refusal_reported:
            self._refusal_reported = True
            return 'invalid_native_wait'
        return None

    def _collect(self):
        while not self.snapshot.done:
            self._keeper.step()

    def _worker(self):
        if self._claim('worker'):
            self._collect()

    def start(self):
        """Configure outputs, then hand off once or collect as the fallback.

        Partial configuration closes stdin once through Keeper but never reads
        either output. Failed thread start uses atomic ownership arbitration;
        a worker that already claimed remains the sole collector.
        """
        if self._started:
            raise RuntimeError('adapter already started')
        self._started = True
        try:
            self._configure(self._fds[id(self.stdout)], False)
            self._configure(self._fds[id(self.stderr)], False)
        except BaseException as exc:
            self.setup_error = type(exc).__name__
            if self._claim('fallback'):
                self._keeper.setup_failed()
            return self.snapshot
        try:
            self._thread = self._thread_factory(target=self._worker)
            self._thread.start()
        except BaseException as exc:
            self.setup_error = type(exc).__name__
            self.request_stop()
            if self._claim('fallback'):
                self._keeper.setup_failed()
                self._collect()
        return self.snapshot
