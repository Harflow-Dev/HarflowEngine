"""Private digest-bound inherited-control worker; ambient stdin is inert."""
import hashlib
import json
import os
from pathlib import Path
import select
import re
import stat
import time
from .apfs_budget import Budget, Commands
from .apfs_packet import read_bound, validate_packet
from .apfs_host import attest, create_mount, paths
from .apfs_pressure import exercise
from . import apfs_volume as volume
from .case import pin
from .mounted_host import acl_clean
from .mounted_packet import identity
from .policy import CustodyError
from .protocol import finite_json, read_record
from .recovery_packet import PYTHON_PINS


def emit(value):
    data = json.dumps(value, separators=(',', ':')).encode() + b'\n'
    if len(data) > 8192 or os.write(1, data) != len(data):
        raise CustodyError('worker protocol bound/short record')


def stop_reader(fd):
    os.set_blocking(fd, False)
    latched = False
    def stopped():
        nonlocal latched
        if latched:
            return True
        ready, _, _ = select.select([fd], [], [], 0)
        if not ready:
            return False
        # EOF or unexpected command bytes both revoke further effects.
        os.read(fd, 1)
        latched = True
        return True
    return stopped


def validate_start(fd, digest, *, clock=time.monotonic):
    if type(fd) is not int or fd <= 2 or not stat.S_ISFIFO(os.fstat(fd).st_mode):
        raise CustodyError('inherited control pipe required')
    with os.fdopen(os.dup(fd), 'rb', buffering=0) as stream:
        frame = finite_json(read_record(stream, clock() + 5, cap=8192), cap=8192)
    if (type(frame) is not dict or set(frame) != {'digest', 'base', 'role', 'overall', 'config'}
            or frame['digest'] != digest or frame['role'] not in ('volume', 'settlement')):
        raise CustodyError('APFS start frame differs')
    base = Path(frame['base'])
    data = read_bound(base / 'packet.json', 65536)
    if len(data) > 65536 or hashlib.sha256(data).hexdigest() != digest:
        raise CustodyError('private selected packet differs')
    packet = validate_packet(finite_json(data, cap=65536), reserved=True, acl_check=lambda path: None)
    if (base != Path(packet['case']) or os.environ.get('HOME') != str(base / 'home')
            or os.environ.get('TMPDIR') != str(base / 'tmp') or os.getuid() != 503):
        raise CustodyError('private worker case/environment differs')
    source = Path(__file__).parent
    if source != base / 'harness' / 'd16_runtime':
        raise CustodyError('worker import outside verified private harness')
    for name, expected in packet['source_manifest'].items():
        if hashlib.sha256(read_bound(source / name, 128 * 1024)).hexdigest() != expected:
            raise CustodyError('private worker source changed')
    if packet['python'] != PYTHON_PINS:
        raise CustodyError('worker Python packet differs')
    for item in PYTHON_PINS.values():
        pin(item['path'], item['sha256'])
    if type(frame['overall']) not in (int, float) or not clock() < frame['overall'] <= clock() + 600:
        raise CustodyError('worker overall deadline differs')
    return frame


def worker_preflight(host):
    host.budget.check()
    pid = os.getpid()
    try:
        session, group = os.getsid(0), os.getpgrp()
    except (AttributeError, OSError) as exc:
        raise CustodyError('original worker session/group unavailable: ' + str(exc)) from exc
    host.budget.check()
    if type(session) is not int or session != pid or group != pid:
        raise CustodyError('original worker must own its numeric session and group')
    boot = host.run(['/usr/sbin/sysctl', '-n', 'kern.bootsessionuuid'], 8)['stdout'].decode().strip()
    if not re.fullmatch('[0-9A-Fa-f]{8}(?:-[0-9A-Fa-f]{4}){3}-[0-9A-Fa-f]{12}', boot):
        raise CustodyError('APFS boot unknown')
    host.boot = boot
    result = dict(boot=boot, worker_pid=pid, worker_session=session)
    host.journal('worker-session-preflight', **result, worker_group=group)
    host.budget.check()
    return result


def volume_run(host, base):
    host.budget.enter('setup')
    for path in (base.parent, base, base / 'mount-root', paths(base)[1]):
        acl_clean(host, path)
    preflight = worker_preflight(host)
    underlying, mounted = create_mount(host, base)
    mount_fd = namespace_fd = host_fd = None
    try:
        host.budget.check()
        mount_fd = os.open(paths(base)[1], os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
        volume.directory(mount_fd, mounted['payload'])
        host.budget.check()
        namespace_fd, namespace = volume.open_namespace(mount_fd, mounted['payload'], guard=host.budget.check)
        host.budget.check()
        acl_clean(host, paths(base)[1] / volume.NAMESPACE)
        identities = dict(mount=mounted['payload'], namespace=namespace)
        host_fd = os.open(base, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
        host_identity = identity(base)
        report = exercise(mount_fd, namespace_fd, identities, host.budget, host.journal,
                  lambda: volume.capacity_host(host_fd, host_identity, journal=host.journal),
                  lambda: attest(host, base, mounted))
    finally:
        close_errors = []
        for name, fd in (('namespace', namespace_fd), ('mount', mount_fd), ('host', host_fd)):
            if fd is not None:
                try:
                    os.close(fd)
                    host.journal('directory-close', name=name, success=True)
                except Exception as exc:
                    close_errors.append(str(exc))
        if close_errors:
            raise CustodyError('directory close uncertain: ' + repr(close_errors))
    host.budget.check()
    return dict(report, underlying=underlying, mounted=mounted,
                **preflight, pids=[os.getpid(), *[child.pid for child in host.children]],
                descriptors_closed=True)


def run(fd, digest):
    frame = validate_start(fd, digest)
    base, role = Path(frame['base']), frame['role']
    phase = 'setup' if role == 'volume' else 'settlement'
    admitted = frame['config'][phase + '_deadline']
    if type(admitted) not in (int, float) or not time.monotonic() < admitted <= frame['overall']:
        raise CustodyError('inherited initial phase expired/unknown')
    announced = {}
    def announce(phase, deadline):
        emit(dict(event='phase', role=role, phase=phase, deadline=deadline))
        announced[phase] = deadline
    budget = Budget(overall=frame['overall'], phases={phase: admitted}, stop=stop_reader(fd),
                    on_enter=announce)
    evidence = base / (role + '-evidence')
    evidence.mkdir(mode=0o700)
    env = dict(PATH='/usr/bin:/bin', HOME=str(base / 'home'), TMPDIR=str(base / 'tmp'), LC_ALL='C')
    host = Commands(evidence, env, budget=budget)
    result = dict(status='preserved', role=role)
    try:
        if time.monotonic() >= admitted:
            raise CustodyError('initial phase expired before worker admission')
        emit(dict(event='ready', role=role, pid=os.getpid(), overall=budget.overall))
        if role == 'volume':
            result = volume_run(host, base)
        else:
            budget.enter('settlement')
            for path in (base.parent, base, base / 'mount-root', paths(base)[1]):
                acl_clean(host, path)
            from .apfs_settlement import settle
            result = settle(host, base, frame['config'])
        host.journal('worker-complete', role=role, result=result)
    except Exception as exc:
        result = dict(status='preserved', role=role, error=str(exc))
        host.journal('worker-preserved', **result)
    finally:
        host.close()
    log = evidence / 'mounted-commands.jsonl'
    data = read_bound(log, 2 * 1024 ** 2)
    emit(dict(event='final', role=role, result=result, journal_sha256=hashlib.sha256(data).hexdigest(),
              journal_bytes=len(data), phase_deadlines=announced))
    return 0 if result['status'] in ('restored', 'detached') else 1
