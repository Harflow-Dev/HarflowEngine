"""Private bound guardian child; importing this module performs no effects."""
import os
from pathlib import Path
import re
import select
import socket
import stat
import subprocess
import threading
import time
from . import binding, held_output_capture_core as output_capture, pid_trace_kernel
from .held_case_spec import pin, load_healthy_spec
from .held_guardian import Guardian
from .held_guardian_host import Host
from .held_guardian_receipts import Result
from .held_guardian_host_census import boot
from .held_guardian_host_io import ENV, BOOT, NUMERIC, INVENTORY, dispatcher
from .held_guardian_system_receipts import ReceiptStore, encode, identity
from .policy import CustodyError


class SystemEffects:
    def __init__(self, spec, recorder, *, os_api=os, popen=subprocess.Popen,
                 select_fn=select.select, socket_factory=socket.socket,
                 clock=time.monotonic, clock_ns=time.monotonic_ns, pause=time.sleep,
                 native_wait=None):
        self.spec, self.recorder, self.os = spec, recorder, os_api
        from .held_guardian_native_wait import freeze
        self.native_wait = freeze(native_wait)
        self.expect_native_wait = native_wait is not None
        self.popen, self.select_fn, self.socket_factory = popen, select_fn, socket_factory
        self.clock, self.clock_ns, self.sleep = clock, clock_ns, pause
        self.stdin, self.stdout = 0, 1
        self.readers, self.writers, self.children = [0], [1], []
        self.deadline = None
        self._write_children = set()
        from .held_guardian_native_wait import configure, call
        configure(self, self.native_wait, frozen=True)
        if self._native_mode:
            guard = self.native_config['interruption']
            for name in ('spawn', 'configure', 'configure_socket', 'read', 'write',
                         'wait_readable', 'listener', 'getsid', 'pin', 'pause',
                         'clock', 'clock_ns'):
                function = getattr(self, name)
                setattr(self, name, lambda *a, _function=function, **k: call(self, _function, *a, **k))

    def spawn(self, argv, env, cwd):
        launch, context = dispatcher(self.spec)
        observer = [str(self.spec['observer']), '--exact', 'd16_observer_server',
                    '--ignored', '--nocapture', '--test-threads=1']
        metadata = [BOOT, NUMERIC, INVENTORY,
                    ['/usr/sbin/lsof', '-t', '+D', str(self.spec['base'] / 'state')],
                    pid_trace_kernel.argv(str(self.spec['kernel_reader']))]
        args = (len(argv) == 6 and argv[:5] == ['/bin/ps', '-ww', '-o', 'args=', '-p']
                and type(argv[-1]) is str and argv[-1].isascii() and argv[-1].isdecimal()
                and not argv[-1].startswith('0') and 0 < int(argv[-1]) <= 2147483647)
        allowed = ((argv == launch and env == context and cwd == self.spec['base'] / 'repo')
            or (argv == observer and env == {'PATH': '/usr/bin:/bin', 'RUST_TEST_NOCAPTURE': '1'}
                and cwd == self.spec['base'])
            or ((argv in metadata or args) and env == ENV and cwd == self.spec['base']))
        if not allowed:
            raise CustodyError('system spawn vocabulary')
        child = self.popen(argv, env=env, cwd=cwd, stdin=subprocess.PIPE,
                           stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                           bufsize=0, close_fds=True)
        self.children.append(child)
        if argv == observer or argv == pid_trace_kernel.argv(str(self.spec['kernel_reader'])):
            self._write_children.add(id(child))
        if not self._native_mode:
            self.readers.extend((child.stdout, child.stderr))
            if argv == observer or argv == pid_trace_kernel.argv(str(self.spec['kernel_reader'])):
                self.writers.append(child.stdin)
        return child

    def configure(self, child):
        if not any(child is x for x in self.children):
            raise CustodyError('unowned child')
        if self._native_mode:
            self.readers.extend((child.stdout, child.stderr))
            if id(child) in self._write_children:
                self.writers.append(child.stdin)
        for stream in (child.stdin, child.stdout, child.stderr):
            self.os.set_blocking(stream.fileno(), False)

    def configure_socket(self, connection):
        connection.setblocking(False)
        self.readers.append(connection)

    def _fd(self, stream):
        return stream if type(stream) is int else stream.fileno()

    def read(self, stream, cap):
        if not any(stream is x for x in self.readers) or type(cap) is not int or not 0 < cap <= 262144:
            raise CustodyError('read capability')
        return self.os.read(self._fd(stream), cap)

    def write(self, stream, data):
        if not any(stream is x for x in self.writers) or type(data) is not bytes:
            raise CustodyError('write capability')
        return self.os.write(self._fd(stream), data)

    def wait_readable(self, stream, deadline):
        if not any(stream is x for x in self.readers):
            raise CustodyError('select capability')
        while self.clock() < deadline:
            remaining = max(0, deadline - self.clock())
            ready, _, _ = self.select_fn([stream], [], [], min(.05, remaining))
            if any(x is stream for x in ready):
                return True
        return False

    def pause(self, seconds):
        if type(seconds) not in (int, float) or not 0 <= seconds <= 1:
            raise CustodyError('pause bound')
        self.sleep(seconds)

    def listener(self):
        return self.socket_factory(socket.AF_UNIX, socket.SOCK_STREAM)

    def getsid(self, pid):
        return self.os.getsid(pid)

    pin = staticmethod(pin)
    corroborate = staticmethod(binding.corroborate)
    checkpoint = staticmethod(output_capture.checkpoint)

    def record(self, kind, payload, deadline):
        return self.recorder.record(kind, payload, deadline)

    def write_init(self, data):
        return self.recorder.exclusive('case', 'held-init.raw', data, self.deadline, 16384)

    def write_ready(self, data):
        return self.recorder.exclusive('case', 'held-ready.json', data, self.deadline, 16384)

    def state_absent(self, base, deadline):
        self.recorder._within(deadline)
        if base != self.spec['base'] or Path(self.recorder.paths['case']) != base:
            raise CustodyError('state case mismatch')
        self.recorder.check('case')
        fd = self.recorder._open('case')
        try:
            try:
                info = self.os.stat('state', dir_fd=fd, follow_symlinks=False)
            except FileNotFoundError:
                result = True
            else:
                if not stat.S_ISDIR(info.st_mode) or info.st_uid != 503 or info.st_mode & 0o077:
                    raise CustodyError('state entry differs')
                result = False
            try:
                again = self.os.stat('state', dir_fd=fd, follow_symlinks=False)
            except FileNotFoundError:
                if not result:
                    raise CustodyError('state disappeared')
            else:
                if result or identity(again) != identity(info):
                    raise CustodyError('state changed')
            self.recorder.check('case')
            self.recorder._within(deadline)
            return result
        finally:
            self.os.close(fd)


def preflight(effects, *, expected_parent, prespawn_ns, expected_groups):
    os_api = effects.os
    if (os_api.getuid() != 503 or os_api.geteuid() != 503
            or type(expected_groups) is not dict
            or set(expected_groups) != {'gid', 'egid', 'supplementary'}
            or any(type(expected_groups[k]) is not int for k in ('gid', 'egid'))
            or type(expected_groups['supplementary']) not in (list, tuple)
            or any(type(g) is not int for g in expected_groups['supplementary'])
            or os_api.getgid() != expected_groups['gid']
            or os_api.getegid() != expected_groups['egid']
            or tuple(os_api.getgroups()) != tuple(expected_groups['supplementary'])
            or os_api.getppid() != expected_parent['pid']
            or type(prespawn_ns) is not int
            or not 0 <= effects.clock_ns() - prespawn_ns <= 5000000000):
        raise CustodyError('child origin admission')
    originals = [os_api.fstat(fd) for fd in (0, 1, 2)]
    if (not all(stat.S_ISFIFO(x.st_mode) for x in originals)
            or len({(x.st_dev, x.st_ino) for x in originals}) != 3):
        raise CustodyError('original pipes')
    for name in os_api.listdir('/dev/fd'):
        if not name.isascii() or not name.isdecimal():
            raise CustodyError('descriptor inventory')
        fd = int(name)
        if fd <= 2:
            continue
        try:
            os_api.fstat(fd)
        except OSError as exc:
            if exc.errno == 9:
                continue
            raise
        raise CustodyError('extra inherited descriptor')
    if any(identity(os_api.fstat(fd)) != identity(originals[fd]) for fd in (0, 1, 2)):
        raise CustodyError('original pipe changed')
    os_api.set_blocking(0, False)
    os_api.set_blocking(1, False)


class BoundHost(Host):
    def __init__(self, spec, effects, expected_parent, expected_boot, prespawn_ns, **kwargs):
        super().__init__(spec, effects, **kwargs)
        self.expected_parent, self.expected_boot = expected_parent, expected_boot
        self.prespawn_ns, self.parent_used = prespawn_ns, False

    def admit(self, deadline):
        if self.parent_used:
            raise CustodyError('parent probe consumed')
        self.parent_used = True
        self.fx.deadline = deadline
        if not 0 <= self.fx.clock_ns() - self.prespawn_ns <= 5000000000:
            raise CustodyError('guardian birth too late')
        pid = self.fx.os.getppid()
        if pid != self.expected_parent['pid']:
            raise CustodyError('original parent changed')
        self.registry.candidates.add(pid)
        try:
            observed = pid_trace_kernel.read(self.registry, pid, deadline)
        finally:
            self.registry.candidates.discard(pid)
        self.fx.record('outer-parent-kernel',
                       dict(expected=self.expected_parent, observed=observed), deadline)
        stable = pid_trace_kernel.FIELDS - {'status'}
        for sample in (self.expected_parent, observed):
            if (type(sample) is not dict or set(sample) != pid_trace_kernel.FIELDS
                    or any(type(sample[k]) is not int for k in stable - {'boot'})
                    or type(sample['boot']) is not str
                    or type(sample['status']) is not int or sample['status'] not in (1, 2, 3, 4)):
                raise CustodyError('original parent identity')
        if any(observed[k] != self.expected_parent[k] for k in stable):
            raise CustodyError('original parent identity')
        current, raw = boot(self.registry, deadline)
        self.fx.record('outer-parent-boot', raw, deadline)
        if current != self.expected_boot or observed['boot'] != current:
            raise CustodyError('original parent boot')
        admission = super().admit(deadline)
        if admission.enrollment.boot != self.expected_boot:
            raise CustodyError('admission boot differs')
        return admission

    def ready(self, admission, ready_at, deadline):
        if admission.enrollment.boot != self.expected_boot:
            raise CustodyError('ready boot differs')
        return super().ready(admission, ready_at, deadline)


def publish(host, result, deadline):
    store = host.fx.recorder
    digest, reasons = None, list(result.reasons)
    try:
        data = encode(host.retained_evidence())
        digest = store.exclusive('recorder', 'held-retained.json', data, deadline, 33554432)
    except BaseException as exc:
        reasons.append('retained_publication:' + type(exc).__name__)
    final = dict(schema='d16-held-final-v1', case_nonce=host.spec['nonce'],
                 registered_boot=host.enrollment.boot if host.enrollment else None,
                 reasons=reasons, qualification_candidate=bool(result.qualification_candidate
                    and digest and store.complete and not reasons),
                 guardian_return_allowed=result.return_allowed,
                 retained_evidence_sha256=digest, incremental_journal_complete=store.complete)
    sha = store.exclusive('recorder', 'held-final.json', encode(final), deadline, 16384)
    store._within(deadline)
    frame = f'D16-HELD-FINAL {host.spec["nonce"]} {sha}\n'.encode('ascii')
    if host.fx.write(host.fx.stdout, frame) != len(frame):
        raise CustodyError('short final frame')
    store._within(deadline)
    return bool(final['qualification_candidate'])


def _run_bound(spec_path, *, expected_parent, expected_boot, prespawn_ns,
              expected_groups, effects, load_spec,
              guardian_factory=Guardian, host_factory=BoundHost, hold_factory=threading.Event):
    """Invoked only by an independently verified closed outer loader."""
    try:
        preflight(effects, expected_parent=expected_parent, prespawn_ns=prespawn_ns,
                  expected_groups=expected_groups)
        effects.recorder.admit()
        spec = load_spec(spec_path)
        overlays = {'fake_interpreter', 'fake_interpreter_sha256',
                    'kernel_reader', 'kernel_reader_sha256'}
        if (set(effects.spec) != set(spec) | overlays
                or any(effects.spec[k] != v for k, v in spec.items())):
            raise CustodyError('bound spec differs')
        for name in ('fake_interpreter', 'kernel_reader'):
            effects.pin(effects.spec[name], effects.spec[name + '_sha256'])
        spec = dict(effects.spec)
        case_path = Path(effects.recorder.paths['case'])
        recorder_path = Path(effects.recorder.paths['recorder'])
        if (case_path != spec['base'] or not case_path.is_absolute()
                or case_path.resolve() != case_path
                or not recorder_path.is_absolute() or recorder_path.resolve() != recorder_path
                or recorder_path == case_path or case_path in recorder_path.parents
                or effects.recorder.pins['case'][:2] == effects.recorder.pins['recorder'][:2]):
            raise CustodyError('bound recorder case context')
        effects.recorder.check('case')
        effects.recorder.check('recorder')
        if type(spec['nonce']) is not str or re.fullmatch('[0-9a-f]{32}', spec['nonce']) is None:
            raise CustodyError('case nonce format')
    except BaseException:
        return 65
    host = host_factory(spec, effects, expected_parent, expected_boot, prespawn_ns)
    guardian = guardian_factory(host, effects.clock)
    try:
        result = guardian.run()
    except BaseException as exc:
        result = Result((), ('guardian_exception:' + type(exc).__name__,), False, False, True)
    mismatch = any(not any(child is item.child for item in host.registry.originals)
                   for child in effects.children)
    configured_mode = vars(effects).get('_native_mode') is True
    if configured_mode:
        from .held_guardian_native_wait import check
        try:
            mismatch |= not check(effects) or not check(host.registry)
        except Exception:
            mismatch = True
        mismatch |= (len(effects.children) != len(host.registry.originals)
                     or len({id(x) for x in effects.children}) != len(effects.children))
    if mismatch:
        result = Result(result.receipts, result.reasons + ('unregistered_original',), False, False, True)
    deadline = min(guardian.birth + 300, prespawn_ns / 1e9 + 305) if guardian.birth is not None else 0
    try:
        qualified = publish(host, result, deadline)
    except BaseException:
        qualified = False
    if not result.return_allowed:
        hold = hold_factory()
        while True:
            try:
                hold.wait()
            except KeyboardInterrupt:
                continue
    return 0 if qualified else 76


def run_bound(spec_path, *, expected_parent, expected_boot, prespawn_ns,
              expected_groups, effects):
    """Fixed healthy entry; no caller-selectable reader, host or hold."""
    return _run_bound(spec_path, expected_parent=expected_parent,
        expected_boot=expected_boot, prespawn_ns=prespawn_ns,
        expected_groups=expected_groups, effects=effects, load_spec=load_healthy_spec)
