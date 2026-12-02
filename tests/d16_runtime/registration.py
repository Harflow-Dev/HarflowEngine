"""External candidate selection followed by exact observer bookends."""
import socket
import time
from pathlib import Path
from .commands import Command
from .policy import CustodyError


def table(deadline, factory=None):
    code, out, err = (factory or Command)(
        ['/bin/ps', '-ww', '-axo', 'pid=,ppid=,pgid=,comm='],
        {'PATH': '/usr/bin:/bin', 'LC_ALL': 'C'}, deadline=deadline).wait()
    if code or err or len(out) > 1024 * 1024:
        raise CustodyError('process inventory unavailable')
    rows = {}
    for line in out.decode('utf-8', errors='strict').splitlines():
        fields = line.strip().split(maxsplit=3)
        if len(fields) != 4 or len(rows) >= 8192:
            raise CustodyError('process inventory malformed or capped')
        try:
            pid, parent, group = map(int, fields[:3])
        except ValueError as exc:
            raise CustodyError('process inventory numeric fields') from exc
        if pid <= 0 or pid in rows:
            raise CustodyError('process inventory duplicate pid')
        rows[pid] = (parent, group, fields[3])
    if not rows:
        raise CustodyError('empty process inventory')
    return rows


def argv(observer, sample, expected, deadline, factory=None):
    identity = sample['identity']
    before = observer.sample(identity.pid)
    code, out, err = (factory or Command)(['/bin/ps', '-ww', '-o', 'args=', '-p', str(identity.pid)],
                             {'PATH': '/usr/bin:/bin', 'LC_ALL': 'C'},
                             deadline=deadline).wait()
    after = observer.sample(identity.pid)
    if (code or err or before != sample or after != sample
            or out.decode().strip().split() != expected):
        raise CustodyError('argv or identity bookends differ')


def writer_candidate(observer, owner, peer, ctl, deadline, factory):
    leader = owner['identity'].pid
    settle_by = min(deadline, time.monotonic() + 3)
    while time.monotonic() < settle_by:
        rows = table(settle_by, factory)
        if leader not in rows or peer not in rows:
            raise CustodyError('registered roles missing from inventory')
        candidates, pending = [], False
        for pid, (parent, group, command) in rows.items():
            if pid in (leader, peer) or (parent != leader and group != leader):
                continue
            # Candidate text grants only a short wait for a transient to disappear.
            # It grants no identity, signal authority or permission to arm while live.
            if parent == leader and Path(command).name == 'ps':
                pending = True
                continue
            candidate = observer.sample(pid)
            if candidate['path'] != str(ctl) or parent != leader:
                raise CustodyError('unexplained owner child or group member')
            argv(observer, candidate, [str(ctl), '__task-writer'], deadline, factory)
            candidates.append(candidate)
        if not pending:
            if len(candidates) != 1:
                raise CustodyError('writer missing or ambiguous')
            return candidates[0]
        time.sleep(.05)
    raise CustodyError('transient helper did not settle before registration')


def enroll(observer, connection, ctl, fake_path, root, deadline, factory=None):
    # Darwin SOL_LOCAL=0 / LOCAL_PEERPID=2, checked against the installed SDK.
    peer = connection.getsockopt(0, 2)
    fake = observer.sample(peer)
    owner = observer.sample(fake['ppid'])
    leader = owner['identity'].pid
    if (fake['zombie'] or owner['zombie'] or owner['path'] != str(ctl)
            or owner['pgid'] != leader or owner['session'] != leader
            or fake['pgid'] != leader or fake['session'] != leader):
        raise CustodyError('owner/fake topology mismatch')
    argv(observer, owner, [str(ctl), '__task-owner', str(root)], deadline, factory)
    # The fake's backend argv is variable; pin script membership instead of parsing
    # shell quoting. All harness-generated paths forbid whitespace.
    code, out, err = (factory or Command)(['/bin/ps', '-ww', '-o', 'args=', '-p', str(peer)],
                             {'PATH': '/usr/bin:/bin', 'LC_ALL': 'C'},
                             deadline=deadline).wait()
    if code or err or str(fake_path) not in out.decode().strip().split():
        raise CustodyError('fake script provenance mismatch')
    writer = writer_candidate(observer, owner, peer, ctl, deadline, factory)
    if (writer['zombie'] or writer['ppid'] != leader
            or writer['pgid'] != leader or writer['session'] != leader):
        raise CustodyError('writer topology mismatch')
    roles = dict(owner=owner, writer=writer, fake=fake)
    for name, sample in roles.items():
        if observer.sample(sample['identity'].pid) != sample:
            raise CustodyError('registration changed')
        observer.register(name, sample['identity'], sample['path'])
    observer.seal()
    return roles


def holders_clear(root, deadline, factory=None):
    code, out, err = (factory or Command)(['/usr/sbin/lsof', '-t', '+D', str(root)],
                             {'PATH': '/usr/bin:/bin'}, deadline=deadline).wait()
    if code != 1 or out.strip() or err.strip():
        raise CustodyError('root holders present or unknown')


def case_inventory_clear(roles, deadline, factory=None):
    owner = roles['owner']['identity'].pid
    rows = table(deadline, factory)
    associated = {pid: row for pid, row in rows.items()
                  if row[0] == owner or row[1] == owner}
    if associated:
        raise CustodyError('case process candidates remain')
