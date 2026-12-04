"""Strict numeric topology and independent session proof for held cases."""
import errno
from .held_guardian_host_io import BOOT, ENV, NUMERIC
from .policy import CustodyError


def numeric(data):
    if type(data) is not bytes or len(data) > 262144:
        raise CustodyError('census byte bound')
    lines = data.decode('ascii').splitlines()
    if len(lines) > 8192:
        raise CustodyError('numeric census row cap')
    rows, sentinel = {}, False
    for line in lines:
        tokens = line.split()
        if len(tokens) != 4 or len(rows) >= 8192:
            raise CustodyError('numeric census shape or rows')
        if any(not x.isascii() or not x.isdecimal() or (len(x) > 1 and x[0] == '0') for x in tokens):
            raise CustodyError('numeric census canonical fields')
        pid, parent, group, uid = map(int, tokens)
        if (pid, parent, group, uid) == (0, 0, 0, 0):
            if sentinel:
                raise CustodyError('duplicate kernel sentinel')
            sentinel = True
            continue
        if (not 1 <= pid <= 2147483647 or pid in rows
                or not 0 <= parent <= 2147483647 or not 0 <= group <= 2147483647
                or not 0 <= uid <= 4294967295):
            raise CustodyError('numeric census bounds or duplicate')
        if pid == 1 and (parent != 0 or uid != 0):
            raise CustodyError('PID 1 identity')
        rows[pid] = (parent, group, uid)
    if 1 not in rows:
        raise CustodyError('PID 1 census missing')
    return rows


def associated(rows, seeds):
    found = set(seeds)
    while True:
        expanded = found | {pid for pid, row in rows.items() if row[0] in found}
        if expanded == found:
            return found & rows.keys()
        found = expanded


def remember(registry, rows, roles):
    seeds = {sample['identity'].pid for sample in roles.values()}
    groups = {sample['pgid'] for sample in roles.values()}
    scoped = associated(rows, seeds | registry.historical)
    scoped |= {pid for pid, row in rows.items() if row[1] in groups}
    registry.historical.update(scoped | seeds)
    if len(registry.historical) > 256:
        raise CustodyError('historical scoped PID cap')
    return scoped


def boot(registry, deadline):
    child = registry.command(BOOT, ENV, deadline=deadline)
    code, out, err = child.wait()
    try:
        import uuid
        value = out.decode('ascii')
        canonical = str(uuid.UUID(value.strip()))
        if (code or err or len(out) != 37 or value[-1:] != '\n'
                or value[:-1] not in (canonical, canonical.upper())):
            raise ValueError('boot')
    except (ValueError, UnicodeError) as exc:
        raise CustodyError('boot probe incomplete') from exc
    return canonical, dict(start_ns=child.started_ns, end_ns=child.ended_ns,
                          argv=list(BOOT), stdout=out, stderr=err, exit_status=code,
                          stdout_eof=child.stdout_eof, stderr_eof=child.stderr_eof)


def live_census(registry, roles, deadline):
    rows = numeric(registry.metadata(NUMERIC, deadline))
    scoped = remember(registry, rows, roles)
    originals = {sample['identity'].pid for sample in roles.values()}
    if scoped != originals or (registry.historical & rows.keys()) - originals:
        raise CustodyError('live scoped discoveries unresolved')
    for sample in roles.values():
        if rows.get(sample['identity'].pid) != (sample['ppid'], sample['pgid'], 503):
            raise CustodyError('live numeric role bookend differs')
    sampled, gone = sessions(registry, rows, roles, deadline, originals)
    return dict(rows=rows, sessions=sampled, vanished=gone)


def census(registry, roles, expected_boot, deadline):
    start_boot, before = boot(registry, deadline)
    child = registry.acquire(NUMERIC, ENV, min(deadline, registry.fx.clock() + 2))
    code, out, err = child.wait()
    if code or err:
        raise CustodyError('numeric census unavailable')
    rows = numeric(out)
    scoped = remember(registry, rows, roles)
    if scoped or registry.historical & rows.keys():
        raise CustodyError('scoped or historical PID remains or reused')
    sampled, gone = sessions(registry, rows, roles, deadline)
    holders(registry, deadline)
    end_boot, after = boot(registry, deadline)
    if start_boot != expected_boot or end_boot != expected_boot:
        raise CustodyError('registered boot mismatch')
    return dict(rows=rows, sessions=sampled, vanished=gone, before=before, after=after)


def sessions(registry, rows, roles, deadline, live_originals=frozenset()):
    original_sessions = {sample['session'] for sample in roles.values()}
    identities = {sample['identity'].pid: sample for sample in roles.values()}
    gone, sampled = [], {}
    sweep_deadline = min(deadline, registry.fx.clock() + 5)
    evidence = dict(rows=rows, sessions=sampled, vanished=gone, error=None)
    registry.session_evidence.append(evidence)
    try:
        for pid in rows:
            if registry.fx.clock() >= sweep_deadline:
                raise CustodyError('session sweep deadline')
            try:
                session = registry.fx.getsid(pid)
            except OSError as exc:
                if exc.errno != errno.ESRCH or pid in registry.historical:
                    raise CustodyError('session sweep unavailable') from exc
                gone.append(pid)
                continue
            if type(session) is not int or not 0 <= session <= 2147483647:
                raise CustodyError('session malformed')
            if pid in live_originals:
                if session != identities[pid]['session']:
                    raise CustodyError('live original session differs')
            elif session in original_sessions:
                registry.historical.add(pid)
                raise CustodyError('session unresolved or original match')
            sampled[pid] = session
        if registry.fx.clock() >= sweep_deadline:
            raise CustodyError('session sweep late')
        return sampled, gone
    except BaseException as exc:
        evidence['error'] = type(exc).__name__ + ':' + str(exc)
        raise
    finally:
        registry.fx.record('session-sweep', evidence, deadline)


def holders(registry, deadline):
    owned = registry.acquire(['/usr/sbin/lsof', '-t', '+D', str(registry.spec['base'] / 'state')],
                               ENV, min(deadline, registry.fx.clock() + 5))
    code, out, err = owned.wait()
    if code != 1 or out != b'' or err != b'':
        raise CustodyError('holders unresolved')


def unacquired_census(registry, deadline):
    """Bracket injected pinned, no-follow state absence; present roots use lsof.

    state_absent(base, deadline) must verify the originally admitted case and
    no-follow state path. Only exact True (absent) or False (present) is proof;
    unavailable or changed identity must raise or return a non-boolean.
    """
    evidence = dict(base=str(registry.spec['base']), absence=[], boot=[], error=None)
    def absence():
        if registry.fx.clock() >= deadline:
            raise CustodyError('state absence deadline')
        value = registry.fx.state_absent(registry.spec['base'], deadline)
        if type(value) is not bool or registry.fx.clock() >= deadline:
            raise CustodyError('state absence unavailable or late')
        evidence['absence'].append(value)
        return value
    try:
        first = absence()
        current, raw = boot(registry, deadline)
        evidence['boot'].append(raw)
        if absence() is not first:
            raise CustodyError('state absence changed across boot')
        if not first:
            holders(registry, deadline)
        after, raw = boot(registry, deadline)
        evidence['boot'].append(raw)
        if absence() is not first or after != current:
            raise CustodyError('state absence or boot changed')
        return current, evidence
    except BaseException as exc:
        evidence['error'] = type(exc).__name__ + ':' + str(exc)
        raise
    finally:
        registry.fx.record('unacquired-state-census', evidence, deadline)
