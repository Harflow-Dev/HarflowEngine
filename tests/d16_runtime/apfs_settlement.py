"""Independent worker census, scoped holder absence and ordinary detach."""
from pathlib import Path
import errno
import os
from .apfs_host import attest, detach
from .policy import CustodyError


def _session(host, pid):
    host.budget.check()
    try:
        sid = os.getsid(pid)
    except ProcessLookupError as exc:
        if exc.errno != errno.ESRCH:
            raise CustodyError('APFS session lookup unknown: ' + str(exc)) from exc
        host.budget.check()
        return None
    except (OSError, AttributeError) as exc:
        raise CustodyError('APFS session lookup unknown: ' + str(exc)) from exc
    host.budget.check()
    if type(sid) is not int or sid < 0:
        raise CustodyError('APFS numeric session unknown')
    return sid


def census(host, base, custody):
    boot = host.run(['/usr/sbin/sysctl', '-n', 'kern.bootsessionuuid'], 8)['stdout'].decode().strip()
    if not custody['boot'] or boot.lower() != custody['boot'].lower():
        raise CustodyError('APFS settlement boot differs')
    leader, original_sid = custody['worker_pid'], custody['worker_session']
    if type(leader) is not int or leader <= 0 or original_sid != leader:
        raise CustodyError('APFS original numeric session unproved')
    rows = host.run(['/bin/ps', '-axo', 'pid=,ppid=,pgid='], 8)['stdout'].decode().splitlines()
    if not rows or len(rows) > 16384:
        raise CustodyError('APFS census empty/row bound')
    prior, seen, vanished, kernel = set(custody['pids']), set(), 0, 0
    for row in rows:
        host.budget.check()
        fields = row.split()
        if len(fields) != 3 or any(not value.isdigit() for value in fields):
            raise CustodyError('APFS census unknown')
        pid, parent, group = map(int, fields)
        if pid in seen:
            raise CustodyError('APFS census duplicate PID')
        seen.add(pid)
        if pid == 0:
            if (parent, group) != (0, 0):
                raise CustodyError('APFS malformed kernel sentinel')
            kernel += 1
            continue
        if pid in prior or parent == leader or group == leader:
            raise CustodyError('prior worker PID/group/parent present or reused')
        session = _session(host, pid)
        if session == original_sid:
            raise CustodyError('original worker session candidate remains')
        vanished += session is None
    if len(seen) <= kernel:
        raise CustodyError('APFS census lacks non-kernel processes')
    host.journal('same-boot-pid-session-absence', prior_pids=sorted(prior), worker=leader,
                 worker_session=original_sid, row_count=len(rows), kernel_sentinel_count=kernel,
                 vanished_unassociated=vanished,
                 boot=boot, scope='UID 503 visible metadata; no containment proof')
    root = Path(base) / 'mount-root'
    for args in (['+D', str(root)], ['+f', '--', str(root / 'payload')]):
        result = host.run(['/usr/sbin/lsof', '-t', *args], 8, allowed=(1,))
        if result['stdout'] or result['stderr']:
            raise CustodyError('APFS holders visible/unknown; no PID filtering')
    host.journal('no-visible-holders', scopes=[str(root), str(root / 'payload')],
                 no_pid_filter=True, uid=503, system_wide_proof=False)


def settle(host, base, config):
    host.budget.check()
    attest(host, base, config['mounted'])
    census(host, base, config['custody'])
    # attest opens only scoped temporary descriptors and closes them before lsof.
    # Re-attestation belongs before holder checks; detach rechecks identities again.
    detach(host, base, config['underlying'], config['mounted'])
    return dict(status='detached', backing_retained=True)
