"""Explicitly invoked private synthetic host; original handles never rediscovered."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import time
import uuid
from .case import Audit, pin
from .observer import Observer
from .policy import CustodyError
from .protocol import finite_json, read_record
from .recovery_coordinator import Rehearsal
from .recovery_custody import Metadata, close_owned
from .recovery_keeper import actor_argv
from .recovery_packet import EXECUTABLE, STUB, rehash_interpreters
from .registration import argv, table


class RecoveryObserver(Observer):
    output_cap = 256 * 1024

    def __init__(self, *args, clock=time.monotonic, sleep=time.sleep, **kwargs):
        self.clock, self.sleep, self.next_sample_at = clock, sleep, None
        super().__init__(*args, **kwargs)
        self.deadline = self.clock() + kwargs.get('lifetime', 300)
        self.phase_deadline = self.deadline

    def request(self, command, timeout=2, *, exact_refusal=False):
        deadline = min(self.deadline, self.phase_deadline, self.clock() + timeout)
        if (self.requests >= 128 or self.output_bytes >= self.output_cap
                or getattr(self, "output_accounting_uncertain", False)):
            raise CustodyError('recovery observer resource cap')
        if isinstance(command, str) and command.split(' ', 1)[0] in {'sample', 'observe', 'pre-reap'}:
            if self.next_sample_at is not None:
                delay = max(0, self.next_sample_at - self.clock())
                if self.clock() + delay >= deadline:
                    raise CustodyError('sampling rate deadline; preserve')
                if delay:
                    self.sleep(delay)
                if self.clock() < self.next_sample_at:
                    raise CustodyError('sampling sleep incomplete; preserve')
            if self.clock() >= deadline:
                raise CustodyError('sampling deadline; preserve')
            self.next_sample_at = self.clock() + .2
        if self.clock() >= deadline:
            raise CustodyError('recovery request deadline; preserve')
        return super().request(command, max(.001, deadline - self.clock()),
                               exact_refusal=exact_refusal)


class Owner:
    def __init__(self, root, case, nonce, deadline):
        self.nonce, self.output_bytes = nonce, 0
        self.argv = actor_argv(STUB, nonce, case, 'owner', deadline)
        self.child = subprocess.Popen(self.argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                      stderr=subprocess.DEVNULL, close_fds=True, bufsize=0,
                      start_new_session=True, cwd=root,
                      env={'PATH': '/usr/bin:/bin', 'PYTHONPATH': str(root)})

    def receive(self, deadline):
        remaining = 256 * 1024 - self.output_bytes
        if remaining <= 0:
            raise CustodyError('actor total output cap')
        data = read_record(self.child.stdout, deadline, cap=min(8192, remaining - 1))
        self.output_bytes += len(data) + 1
        if self.output_bytes > 256 * 1024:
            raise CustodyError('actor total output cap')
        return finite_json(data)

    def command(self, action, deadline):
        data = json.dumps(dict(nonce=self.nonce, action=action)).encode() + b'\n'
        os.set_blocking(self.child.stdin.fileno(), False)
        if os.write(self.child.stdin.fileno(), data) != len(data):
            raise CustodyError('partial owner command; preserve')
        return self.receive(deadline)

    def wait(self, deadline):
        try:
            return self.child.wait(timeout=max(.001, deadline - time.monotonic()))
        except subprocess.TimeoutExpired as exc:
            raise CustodyError('guardian owner wait unresolved; preserve') from exc


def copy_sources(packet, base):
    source = Path(__file__).parent
    target = base / 'tests' / 'd16_runtime'
    target.mkdir(parents=True, mode=0o700)
    (base / 'tests' / '__init__.py').write_text('')
    for name, digest in packet['source_manifest'].items():
        data = (source / name).read_bytes()
        if hashlib.sha256(data).hexdigest() != digest:
            raise CustodyError('source changed before private copy')
        path = target / name
        with path.open('xb') as output:
            output.write(data)
        os.chmod(path, 0o600)
    observer = base / 'observer'
    shutil.copyfile(packet['observer']['path'], observer)
    observer.chmod(0o700)
    pin(observer, packet['observer']['sha256'])
    return observer


def enroll(observer, owner, ready, case, nonce, deadline, factory=None):
    expected_roles = {'writer', 'fake', 'extra'} if case == 'C' else {'writer', 'fake'}
    if (set(ready) != {'nonce', 'event', 'role', 'pid', 'children'}
            or ready['nonce'] != nonce or ready['event'] != 'ready'
            or ready['role'] != 'owner' or ready['pid'] != owner.child.pid
            or type(ready['children']) is not dict or set(ready['children']) != expected_roles
            or any(type(pid) is not int or pid <= 1 for pid in ready['children'].values())
            or len(set(ready['children'].values()) | {owner.child.pid}) != len(expected_roles) + 1):
        raise CustodyError('owner ready roles differ')
    roles = {'owner': observer.sample(owner.child.pid)}
    for role, pid in ready['children'].items():
        roles[role] = observer.sample(pid)
    leader = owner.child.pid
    boot = roles['owner']['identity'].boot_uuid
    for role, sample in roles.items():
        if (sample['path'] != EXECUTABLE or sample['zombie']
                or sample['pgid'] != leader or sample['session'] != leader
                or sample['identity'].boot_uuid != boot
                or (role != 'owner' and sample['ppid'] != leader)):
            raise CustodyError('synthetic topology/executable differs')
        expected = owner.argv if role == 'owner' else actor_argv(
            EXECUTABLE, nonce, case, role, float(owner.argv[-1]) - 2)
        # ps reports the final framework executable even when launched via stub.
        expected = [EXECUTABLE, *expected[1:]]
        argv(observer, sample, expected, deadline, factory)
    for role in ('owner', 'writer', 'fake'):
        sample = roles[role]
        if observer.sample(sample['identity'].pid) != sample:
            raise CustodyError('pre-seal identity changed')
        if observer.register(role, sample['identity'], sample['path']) != 'registered':
            raise CustodyError('registration reply differs')
    if observer.seal() != 'sealed':
        raise CustodyError('seal reply differs')
    return roles


def census(observer, roles, role, deadline, audit, factory=None):
    before = observer.sample(roles['writer' if role == 'writer' else 'owner']['identity'].pid)
    rows = table(deadline, factory)
    after = observer.sample(before['identity'].pid)
    if before != after or before['identity'] != roles['writer' if role == 'writer' else 'owner']['identity']:
        raise CustodyError('census identity bookends differ')
    leader = roles['owner']['identity'].pid
    if role == 'owner':
        extra = roles['extra']
        if observer.sample(extra['identity'].pid) != extra or rows.get(extra['identity'].pid, (None, None))[:2] != (leader, leader):
            raise CustodyError('extra group child unproved')
    elif leader in rows:
        raise CustodyError('original owner remains in census')
    audit.write('negative-probe-census', role=role, row_count=len(rows),
                scoped_rows={pid: row for pid, row in rows.items()
                             if pid == leader or row[0] == leader or row[1] == leader},
                boot=before['identity'].boot_uuid)


def final_census(observer, roles, deadline, audit, factory=None):
    # A complete table plus immutable original-role observations; no PID retargeting.
    writer = roles['writer']['identity']
    for role in ('fake', 'writer', 'owner'):
        value = observer.observe(role)
        audit.write('final-observation', role=role, value=value)
        if value != 'dead':
            raise CustodyError('final original role not dead')
    before = observer.sample(os.getpid())
    rows = table(deadline, factory)
    leader = roles['owner']['identity'].pid
    if any(pid == leader or parent == leader or group == leader
           for pid, (parent, group, _) in rows.items()):
        raise CustodyError('final associated census not clear')
    # A same-boot independent sample is still required after all roles are gone.
    sample = observer.sample(os.getpid())
    if sample != before or sample['identity'].boot_uuid != writer.boot_uuid:
        raise CustodyError('final census boot differs')
    audit.write('final-census', row_count=len(rows), scoped_rows={}, boot=writer.boot_uuid)


def run_case(packet, base, case, outer_deadline):
    started = time.monotonic()
    if outer_deadline - started < 75:
        raise CustodyError('remaining outer lifetime insufficient')
    deadline = started + 55
    case_root = base / case
    case_root.mkdir(mode=0o700)
    audit = Audit(case_root)
    observer = owner = None
    metadata = Metadata(audit)
    failures = []
    try:
        executable = copy_sources(packet, case_root)
        observer = RecoveryObserver(str(executable), packet['observer']['sha256'], lifetime=55)
        observer.phase_deadline = min(deadline, time.monotonic() + 10)
        nonce = uuid.uuid4().hex
        owner = Owner(case_root, case, nonce, deadline - 2)
        audit.write('owned-handles', owner=owner.child.pid, observer=observer.child.pid,
                    owner_argv=owner.argv, nonce=nonce, deadline=deadline)
        ready = owner.receive(observer.phase_deadline)
        roles = enroll(observer, owner, ready, case, nonce, observer.phase_deadline, metadata.start)
        audit.write('sealed-synthetic-roles', roles=roles)
        controller = Rehearsal(observer, owner, audit, deadline,
                        census=lambda role, limit: census(observer, roles, role, limit, audit, metadata.start))
        controller.run_case(case)
        observer.phase_deadline = deadline
        final_census(observer, roles, deadline, audit, metadata.start)
    except Exception as exc:
        failures.append(str(exc))
    finally:
        try:
            close_owned(owner, observer, metadata, audit, deadline)
        except Exception as exc:
            failures.append(str(exc))
        try:
            rehash_interpreters(packet, audit)
        except Exception as exc:
            failures.append('post-case rehash: ' + str(exc))
        if time.monotonic() >= deadline:
            failures.append('case deadline exceeded')
        try:
            audit.write('case-final', failures=failures, generic_signals=False)
            audit.receipt(dict(case=case, synthetic=True, settled=not failures,
                               errors=failures, release_qualified=False))
        finally:
            audit.close()
    if failures:
        raise CustodyError('synthetic case failed; preserve: ' + repr(failures))
