"""Retained metadata child handles and signal-free failure settlement."""
import hashlib
import time
from .commands import Command
from .policy import CustodyError


class Metadata:
    def __init__(self, audit):
        self.audit, self.children = audit, []

    def start(self, argv, env, **options):
        child = Command(argv, env, **options)
        self.children.append(child)
        self.audit.write('metadata-owned-handle', pid=child.child.pid, argv=argv)
        return child

    def settle(self):
        failures = []
        for child in self.children:
            try:
                code, out, err = child.wait()
                self.audit.write('metadata-actual-wait', pid=child.child.pid, code=code,
                                 stdout_bytes=len(out), stderr_bytes=len(err),
                                 stdout_sha256=hashlib.sha256(out).hexdigest(),
                                 stderr_sha256=hashlib.sha256(err).hexdigest())
            except Exception as exc:
                failures.append(dict(pid=child.child.pid, error=str(exc)))
        if failures:
            raise CustodyError(f'metadata custody unresolved; preserve: {failures}')


def close_owned(owner, observer, metadata, audit, deadline):
    failures = []
    def record(event, **fields):
        try:
            audit.write(event, **fields)
        except Exception as exc:
            failures.append('audit: ' + str(exc))
    if owner is not None:
        try:
            if not owner.child.stdin.closed:
                owner.child.stdin.close()
            record('owner-control-closed-without-signal', pid=owner.child.pid)
            code = owner.wait(deadline)
            record('guardian-owned-actual-owner-final-wait', pid=owner.child.pid, code=code)
        except Exception as exc:
            failures.append('owner: ' + str(exc))
            record('owner-wait-preserved', pid=owner.child.pid, error=str(exc))
    try:
        metadata.settle()
    except Exception as exc:
        failures.append(str(exc))
    if observer is not None:
        try:
            if observer.child.stdin.closed:
                code = observer.child.wait(timeout=max(.001, deadline - time.monotonic()))
            else:
                code = observer.close(timeout=max(.001, min(2, deadline - time.monotonic())))
            record('guardian-owned-actual-observer-final-wait', pid=observer.child.pid, code=code)
            if code:
                failures.append('observer nonzero wait')
        except Exception as exc:
            failures.append('observer: ' + str(exc))
            record('observer-wait-preserved', pid=observer.child.pid, error=str(exc))
    if failures:
        raise CustodyError('signal-free final custody unresolved; preserve: ' + repr(failures))
