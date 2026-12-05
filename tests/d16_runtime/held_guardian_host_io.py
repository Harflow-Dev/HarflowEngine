"""Injected original-child registry for the private held guardian host."""
import hashlib
from decimal import Decimal
from types import MappingProxyType
from .held_guardian_receipts import Ready
from . import pid_trace_kernel, held_guardian_native_wait as native
from .policy import CustodyError
from .release_observer_evidence import decode_observation

ENV = {'PATH': '/usr/bin:/bin', 'LC_ALL': 'C'}
INVENTORY = ['/bin/ps', '-ww', '-axo', 'pid=,ppid=,pgid=,comm=']
NUMERIC = ['/bin/ps', '-axo', 'pid=,ppid=,pgid=,uid=']
BOOT = ['/usr/sbin/sysctl', '-n', 'kern.bootsessionuuid']
BUDGETS = {'admit': 50, 'pre_close': 24, 'fake': 58, 'writer': 58, 'owner': 58, 'final': 8}


def dispatcher(spec):
    base = spec['base']
    argv = [str(spec['ctl']), 'run', '--backend', 'claude', '--freedom', 'unrestricted',
            '--repo', str(base / 'repo'), '--prompt', 'D16 finite offline custody check', '--json']
    env = dict(PATH=str(base / 'bin') + ':/usr/bin:/bin', HOME=str(base / 'home'),
        TMPDIR=str(base / 'tmp'), HARFLOW_STATE_ROOT=str(base / 'state'),
        D16_CONTROL_SOCKET=str(base / 'control.sock'), D16_NONCE=spec['nonce'],
        D16_MODE='output-control')
    return argv, env


class ObserverChild:
    """Retain original handles and delegate only a phase-bounded original wait."""
    def __init__(self, original, clock, deadline, *, owned=None):
        self.original, self.clock, self.deadline = original, clock, deadline
        self.owned = self._owned = owned
        self._active = owned is not None and native.active(owned)
        self._bound_active = self._active
        if self._active:
            if original is not owned.original_child:
                raise CustodyError('observer original binding changed')
            native.facade(owned)
            self.stdin, self.stdout, self.stderr = (owned.original_streams[k]
                for k in ('stdin', 'stdout', 'stderr'))
            self.pid = owned.original_pid
        else:
            self.stdin, self.stdout, self.stderr = original.stdin, original.stdout, original.stderr
            self.pid = original.pid

    def _check_policy(self):
        if self._active is not self._bound_active:
            raise CustodyError('observer native wait policy changed')
        if self._bound_active:
            self._check()

    def _check(self):
        if self._active is not self._bound_active:
            raise CustodyError('observer native wait policy changed')
        if self._bound_active:
            native.active(self._owned)
        if (self.owned is not self._owned or self.original is not self._owned.child
                or any(getattr(self, k) is not self._owned.original_streams[k]
                       for k in ('stdin', 'stdout', 'stderr'))):
            raise CustodyError('observer original binding changed')

    def poll(self):
        self._check_policy()
        if self._bound_active:
            self._check()
            return native.facade(self._owned).poll()
        return self.original.poll()

    def wait(self, *, timeout):
        self._check_policy()
        if self._bound_active:
            self._check()
            remaining = native.call(self._owned.registry, lambda: max(0, self.deadline() - self.clock()))
        else:
            remaining = max(0, self.deadline() - self.clock())
        if self._bound_active:
            self._check()
            return native.facade(self._owned).wait(timeout=min(timeout, remaining))
        return self.original.wait(timeout=min(timeout, remaining))


def record_observer(host):
    observer = host.observer
    if observer is None:
        return
    out, err, exchanges = host.observer_recorded
    payload = dict(stdout=bytes(observer.raw_stdout[out:]), stderr=bytes(observer.raw_stderr[err:]),
                   exchanges=observer.exchanges[exchanges:], stdout_eof=observer.stdout_eof,
                   stderr_eof=observer.stderr_eof, wait_result=observer.wait_result,
                   stdin_closed=observer.stdin_closed, errors=tuple(observer.errors))
    if host.registry._native_mode:
        owned = next(x for x in host.registry.originals if x.kind == 'observer')
        payload['native_wait'] = native.facts(owned)
    host.observer_recorded = len(observer.raw_stdout), len(observer.raw_stderr), len(observer.exchanges)
    try:
        native.call(host.registry, host.fx.record, 'observer-evidence', payload, host.phase_deadline)
    except BaseException:
        host.observer_fault = True
        raise


def record_owned(owned, deadline):
    if owned.record_attempted:
        return
    owned.record_attempted = True
    try:
        native.call(owned.registry, owned.registry.fx.record, 'owned-result', owned_facts(owned), deadline)
    except BaseException:
        owned.failed = True
        raise


class Owned:
    def __init__(self, registry, child, argv, deadline, cap, kind):
        self.registry, self.child = registry, child
        self._native_registry = registry
        self._native_mode = native.check(registry)
        self._native_policy_error = None
        self.original_child = child
        self.argv, self.deadline, self.cap, self.kind = tuple(argv), deadline, cap, kind
        self.stdout, self.stderr = bytearray(), bytearray()
        self.stdout_eof = self.stderr_eof = False
        self.stdout_close_attempted = self.stderr_close_attempted = False
        self.stdout_closed = self.stderr_closed = False
        self.stdout_close_error = self.stderr_close_error = None
        self.wait_result = None
        self.failed = False
        self.stdin_close_attempted = self.stdin_closed = False
        self.record_attempted = False
        self.configured = False
        self.started_ns = None
        self.ended_ns = None
        self.native_wait = None
        self.native_events = {}
        self.native_recorder_error = None
        self.bound_native_wait = None
        self.original_pid = None
        self.input_unresolved = False
        self.original_streams = {}
        if not self._native_mode:
            self.original_streams = {k: getattr(child, k) for k in ('stdin', 'stdout', 'stderr')}

    @property
    def complete(self):
        return (self.stdout_eof and self.stderr_eof and self.stdout_closed
                and self.stderr_closed and self.wait_result is not None
                and native.settled(self, self.wait_result))

    def step(self):
        native.call(self.registry, lambda: None)
        if self.input_unresolved:
            raise CustodyError('metadata input unresolved')
        if native.active(self):
            native.facade(self)
        if not self.configured:
            raise CustodyError('original nonblocking setup unresolved')
        for name, cap in (('stdout', self.cap), ('stderr', 4096)):
            if getattr(self, name + '_eof'):
                continue
            try:
                data = native.call(self.registry, lambda: self.registry.fx.read(getattr(self.child, name), 4096))
            except BlockingIOError:
                continue
            except Exception:
                self.failed = True
                continue
            if type(data) is not bytes:
                self.failed = True
                raise CustodyError('owned nonbinary read')
            if not data:
                setattr(self, name + '_eof', True)
                setattr(self, name + '_close_attempted', True)
                try:
                    native.call(self.registry, lambda: getattr(self.child, name).close())
                    setattr(self, name + '_closed', True)
                except BaseException as exc:
                    self.failed = True
                    setattr(self, name + '_close_error', type(exc).__name__)
                    if not isinstance(exc, Exception):
                        raise
                continue
            target = getattr(self, name)
            allowed = min(cap - len(target), 16777216 - self.registry.retained)
            target.extend(data[:max(0, allowed)])
            self.registry.retained += min(len(data), max(0, allowed))
            if len(data) > allowed:
                self.failed = True
        if self.stdout_eof and self.stderr_eof and self.wait_result is None:
            try:
                self.wait_result = (native.facade(self).wait(timeout=0) if native.active(self)
                                    else self.child.wait(timeout=0))
                if self.wait_result is not None and type(self.wait_result) is not int:
                    self.wait_result = None
                    self.failed = True
            except TimeoutError:
                pass
            except Exception as exc:
                # subprocess.TimeoutExpired is deliberately not a wait receipt.
                if type(exc).__name__ != 'TimeoutExpired':
                    raise
        if self.stdout_eof and self.stderr_eof and self.wait_result is not None:
            if self.ended_ns is None:
                self.ended_ns = self.registry.fx.clock_ns()
        return self.complete

    def wait(self):
        native.active(self)
        while self.registry.fx.clock() < self.deadline:
            if self.step():
                record_owned(self, self.deadline)
                if self.failed or self.registry.fx.clock() >= self.deadline:
                    break
                return self.wait_result, bytes(self.stdout), bytes(self.stderr)
            self.registry.fx.pause(min(.01, max(0, self.deadline - self.registry.fx.clock())))
        self.failed = True
        raise CustodyError('owned command incomplete or late')


class Registry:
    def __init__(self, spec, effects):
        self.spec, self.fx = spec, effects
        native.configure(self, vars(effects).get('native_wait'),
                         frozen=vars(effects).get('native_config') is vars(effects).get('native_wait')
                         and vars(effects).get('native_wait') is not None)
        self.originals, self.counts = [], dict.fromkeys(BUDGETS, 0)
        self.phase, self.retained = 'admit', 0
        self.candidates, self.historical = set(), set()
        self.inventory_count = 0
        self.observer = None
        self.session_evidence = []

    def _admit(self, argv, env, input_data):
        if env != ENV or self.phase not in BUDGETS:
            raise CustodyError('metadata environment or phase')
        if self.counts[self.phase] >= BUDGETS[self.phase]:
            raise CustodyError('metadata phase allocation')
        if any(x.kind == 'metadata' and not x.complete for x in self.originals):
            raise CustodyError('prior metadata custody unresolved')
        if argv == INVENTORY:
            if self.phase != 'admit' or self.inventory_count >= 16:
                raise CustodyError('enrollment inventory allocation')
            self.inventory_count += 1
        elif argv[:5] == ['/bin/ps', '-ww', '-o', 'args=', '-p'] and len(argv) == 6:
            token = argv[-1]
            if (self.phase != 'admit' or not token.isascii() or not token.isdecimal() or token.startswith('0')
                    or int(token) not in self.candidates):
                raise CustodyError('unsampled argv candidate')
        elif argv not in (NUMERIC, BOOT, ['/usr/sbin/lsof', '-t', '+D', str(self.spec['base'] / 'state')]):
            if argv != pid_trace_kernel.argv(str(self.spec['kernel_reader'])):
                raise CustodyError('metadata command vocabulary')
            if (type(input_data) is not bytes or not input_data.endswith(b'\n')
                    or not input_data[:-1].isdigit() or input_data.startswith(b'0')
                    or not 1 <= int(input_data[:-1]) <= 2147483647
                    or int(input_data[:-1]) not in self.candidates):
                raise CustodyError('kernel stdin bounds')
            return
        if input_data is not None:
            raise CustodyError('unexpected metadata stdin')

    def acquire(self, argv, env, deadline, *, kind='metadata', input_data=None):
        native.call(self, lambda: None)
        if native.check(self) and any(x.input_unresolved for x in self.originals):
            raise CustodyError('prior metadata input unresolved')
        if self.fx.clock() >= deadline:
            raise CustodyError('command deadline before acquisition')
        if kind == 'metadata':
            self._admit(argv, env, input_data)
            self.counts[self.phase] += 1
        elif kind not in ('dispatcher', 'observer') or any(x.kind == kind for x in self.originals):
            raise CustodyError('original role allocation')
        elif kind == 'dispatcher' and (argv, env) != dispatcher(self.spec):
            raise CustodyError('dispatcher fixed context')
        elif kind == 'observer' and (argv != [str(self.spec['observer']), '--exact',
                'd16_observer_server', '--ignored', '--nocapture', '--test-threads=1']
                or env != {'PATH': '/usr/bin:/bin', 'RUST_TEST_NOCAPTURE': '1'}):
            raise CustodyError('observer fixed context')
        started_ns = self.fx.clock_ns()
        cwd = self.spec['base'] / 'repo' if kind == 'dispatcher' else self.spec['base']
        child = native.call(self, self.fx.spawn, list(argv), dict(env), cwd)
        cap = 262144 if argv in (INVENTORY, NUMERIC) else (16384 if kind == 'dispatcher' else 4096)
        owned = Owned(self, child, argv, deadline, cap, kind)
        self.originals.append(owned)
        owned.started_ns = started_ns
        owned.environment, owned.cwd = dict(env), cwd
        try:
            native.bind(owned)
            native.call(self, self.fx.record, 'owned-acquired', dict(pid=owned.original_pid if native.check(self) else child.pid, argv=tuple(argv),
                environment=dict(env), cwd=str(cwd), start_ns=started_ns), deadline)
            native.call(self, self.fx.configure, child)
            owned.configured = True
            if kind != 'observer':
                if native.check(self):
                    if input_data is not None:
                        owned.input_unresolved = True
                        count = native.call(self, self.fx.write, owned.original_streams['stdin'], input_data)
                        if type(count) is not int or count != len(input_data):
                            raise CustodyError('short metadata input')
                        owned.input_unresolved = False
                    owned.stdin_close_attempted = True
                    native.close_stdin(owned)
                    owned.stdin_closed = True
                else:
                    try:
                        if input_data is not None and self.fx.write(child.stdin, input_data) != len(input_data):
                            raise CustodyError('short metadata input')
                    finally:
                        owned.stdin_close_attempted = True
                        child.stdin.close()
                        owned.stdin_closed = True
            if self.fx.clock() >= deadline:
                raise CustodyError('command setup deadline')
        except BaseException:
            owned.failed = True
            raise
        return owned

    def command(self, argv, env, *, deadline, input_data=None):
        return self.acquire(argv, env, min(deadline, self.fx.clock() + 1), input_data=input_data)

    def metadata(self, argv, deadline, input_data=None):
        owned = self.command(argv, ENV, deadline=deadline, input_data=input_data)
        code, out, err = owned.wait()
        if code or err:
            raise CustodyError('metadata result')
        return out

    @property
    def config(self):
        return {'kernel_reader': str(self.spec['kernel_reader'])}


def ready_notification(self, admission, ready_at, deadline):
    if self.ready_attempted or admission is not self.admission or self.receipt is None:
        raise CustodyError('ready one-shot or admission')
    self.ready_attempted = True
    self._within(deadline)
    ns = int(Decimal(repr(ready_at)) * 10**9)
    if ns <= 0:
        raise CustodyError('ready timestamp')
    frame = f'D16-HELD-READY {self.spec["nonce"]} {ns} {hashlib.sha256(self.receipt).hexdigest()}\n'.encode()
    if self.fx.write(self.fx.stdout, frame) != len(frame):
        raise CustodyError('short ready notification')
    self._within(deadline)
    return Ready()


def owned_facts(owned):
    active = owned._native_mode
    result = dict(pid=owned.original_pid if active else owned.child.pid, argv=owned.argv, kind=owned.kind,
        stdout=bytes(owned.stdout), stderr=bytes(owned.stderr), wait_result=owned.wait_result,
        start_ns=owned.started_ns, end_ns=owned.ended_ns, failed=owned.failed,
        stdin_closed=owned.stdin_closed, stdin_close_attempted=owned.stdin_close_attempted,
        configured=owned.configured, record_attempted=owned.record_attempted,
        original=id(owned.original_child), environment=dict(owned.environment), cwd=str(owned.cwd),
        original_handles={name: id(owned.original_streams[name])
                          for name in owned.original_streams})
    for stream in ('stdout', 'stderr'):
        for suffix in ('eof', 'close_attempted', 'closed', 'close_error'):
            result[stream + '_' + suffix] = getattr(owned, stream + '_' + suffix)
    if owned._native_mode:
        result['native_wait'] = native.facts(owned)
    return result


def immutable(value):
    if isinstance(value, dict):
        return MappingProxyType({key: immutable(item) for key, item in value.items()})
    if isinstance(value, (list, tuple)):
        return tuple(immutable(item) for item in value)
    if isinstance(value, bytearray):
        return bytes(value)
    return value


def retained_snapshot(host):
    """Copy retained evidence without I/O or retrying any failed journal write."""
    observer = host.observer
    raw = None if observer is None else dict(stdout=bytes(observer.raw_stdout),
        stderr=bytes(observer.raw_stderr), exchanges=observer.exchanges,
        canonical_frames=observer.canonical_frames, stdout_eof=observer.stdout_eof,
        stderr_eof=observer.stderr_eof, wait_result=observer.wait_result,
        stdin_closed=observer.stdin_closed, close_attempted=observer.close_attempted,
        early_exit_result=observer.early_exit_result, errors=observer.errors,
        pending_helpers=tuple(sorted(observer.pending_helpers)),
        capture_complete=observer.capture_complete)
    result = dict(schema='d16-held-host-retained-v1',
        originals=[owned_facts(item) for item in host.registry.originals], observer=raw,
        observer_fault=host.observer_fault, observer_recorded=host.observer_recorded,
        raw_boot=host.raw_boot, observations=host.observations,
        rejected_observations=host.rejected_observations,
        session_evidence=host.registry.session_evidence, ready=host.receipt, init=host.init_bytes,
        roles=host.records, historical=tuple(sorted(host.registry.historical)),
        census={name: getattr(host, name, None) for name in
                ('zero_evidence', 'readiness_census', 'pre_close_census', 'final_evidence')},
        registry=dict(counts=host.registry.counts, phase=host.registry.phase,
                      retained=host.registry.retained),
        socket_close_attempted=tuple(sorted(host.socket_close_attempted)))
    if host.registry._native_mode:
        result['registry'].update(native_wait_mode=True,
            native_policy_error=host.registry._native_policy_error)
        result['raw_guardian_roster'] = native.roster(host.registry)
    return immutable(result)


def observation_evidence(host, pin, bracket, status, deadline):
    entry = dict(bracket=bracket, decoded=None)
    host.observations.append(entry)
    try:
        host.fx.record('role-observation-raw', bracket, deadline)
        decoded = decode_observation(pin, bracket)
        expected = {'dead': 'observed_absent', 'matching': 'reported_matching',
                    'exited': 'reported_exited'}
        if status not in expected or decoded['status'] != expected[status]:
            raise CustodyError('adverse or inconsistent role observation')
        entry['decoded'] = decoded
        host.fx.record('role-observation-decoded', decoded, deadline)
        return decoded
    except BaseException as exc:
        host.observer_fault = True
        rejection = dict(index=len(host.observations) - 1,
                         reason=(type(exc).__name__ + ':' + str(exc))[:256])
        host.rejected_observations.append(rejection)
        try:
            host.fx.record('role-observation-rejected', rejection, deadline)
        except BaseException:
            pass
        raise
