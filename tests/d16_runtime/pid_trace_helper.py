"""Cooperative helper implementation, inert until a later pinned launcher calls it."""
import errno
import fcntl
import json
import os
import select
import time


def _report(record, deadline, clock):
    record.update(wall=time.time(), monotonic=clock())
    raw = json.dumps(record, separators=(',', ':'), allow_nan=False).encode() + b'\n'
    if len(raw) > 512 or clock() >= deadline:
        raise RuntimeError('report bound')
    if os.write(1, raw) != len(raw):
        raise RuntimeError('partial report')


def _command(deadline, clock):
    data = bytearray()
    while clock() < deadline:
        ready, _, _ = select.select([0], [], [], min(.05, max(0, deadline-clock())))
        if ready:
            value = os.read(0, 1)
            if not value:
                return None
            data.extend(value)
            if value == b'\n':
                return bytes(data)
            if len(data) > 7:
                raise RuntimeError('control bound')
    return None


def _probes(fds, target, deadline, clock):
    a, b, c, lease = (fds[k] for k in ('A', 'B', 'C', 'L'))
    if clock() >= deadline:
        raise RuntimeError('workload deadline')
    result = os.write(a, b'calibration\n')
    _report(dict(probe='write', fd=a, result=result), deadline, clock)
    try:
        os.write(c, b'x')
    except OSError as exc:
        if exc.errno != errno.EBADF:
            raise
        _report(dict(probe='ebadf', fd=c, errno=exc.errno), deadline, clock)
    else:
        raise RuntimeError('read_only_write_succeeded')
    result = fcntl.fcntl(a, fcntl.F_FULLFSYNC)
    _report(dict(probe='fullfsync', fd=a, result=result), deadline, clock)
    fcntl.lockf(lease, fcntl.LOCK_EX | fcntl.LOCK_NB)
    _report(dict(probe='setlk', fd=lease, result=0), deadline, clock)
    os.close(a)
    reopened = os.open(target, os.O_RDWR | os.O_NOFOLLOW | os.O_CLOEXEC)
    if reopened != a:
        os.close(reopened)
        raise RuntimeError('reopen_number_mismatch')
    _report(dict(probe='reopen', fd=a, result=reopened), deadline, clock)
    result = os.dup2(b, a, inheritable=True)
    _report(dict(probe='dup2', source=b, target=a, result=result), deadline, clock)
    d = fcntl.fcntl(b, fcntl.F_DUPFD, max(fds.values()) + 1)
    fds['D'] = d
    _report(dict(probe='dupfd', source=b, result=d), deadline, clock)


def cooperate(case, *, clock=time.monotonic):
    """Private callable only; caller must supply later reviewed case/host binding."""
    os.set_blocking(1, False)
    origin, fds = clock(), {}
    target, lease, marker = (os.path.join(case, p) for p in ('target', 'lease', 'marker'))
    exclusive = os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW | os.O_CLOEXEC
    try:
        fds['A'] = os.open(target, exclusive | os.O_RDWR, 0o600)
        fds['B'] = os.open(target, os.O_RDWR | os.O_NOFOLLOW | os.O_CLOEXEC)
        fds['C'] = os.open(target, os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC)
        fds['L'] = os.open(lease, exclusive | os.O_RDWR, 0o600)
        marker_fd = os.open(marker, exclusive | os.O_RDWR, 0o600)
        os.close(marker_fd)
        _report(dict(probe='prepared', pid=os.getpid(), fds=fds,
                     control=dict(stdin=0, stdout=1)), origin+5, clock)
        if _command(origin+20, clock) != b'arm\n':
            return
        for _ in range(80):
            fd = os.open(marker, os.O_RDONLY | os.O_NOFOLLOW | os.O_CLOEXEC)
            os.close(fd)
            ready, _, _ = select.select([0], [], [], .05)
            if ready:
                if _command(origin+20, clock) != b'go\n':
                    return
                # Controller passes a remaining bound in its own release protocol;
                # this helper also enforces its independent absolute safety limit.
                _probes(fds, target, min(origin+20, clock()+1.75), clock)
                if _command(origin+20, clock) != b'finish\n':
                    return
                _report(dict(probe='finished'), origin+20, clock)
                return
            if clock() >= origin+20:
                return
    finally:
        for fd in fds.values():
            try:
                os.close(fd)
            except OSError:
                pass
