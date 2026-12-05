"""Explicitly injected private host port; construction performs no host effects."""
import hashlib
import json
import re
from . import pid_trace_kernel, registration
from .held_guardian_host_io import (
    ENV, INVENTORY, Registry, ObserverChild, dispatcher, record_observer, record_owned, ready_notification,
    retained_snapshot, observation_evidence,
)
from .held_guardian_host_census import boot, census, live_census, unacquired_census
from .held_guardian_receipts import (
    Admission, Enrollment, FakeClose, FinalCustody, Input, Observation,
    OwnedCustody, PreClose,
)
from .held_observer import HeldObserver
from . import held_guardian_native_wait as native
from .policy import CustodyError
from .protocol import finite_json


def packed(value):
    return json.dumps(value, sort_keys=True, separators=(',', ':'), ensure_ascii=True).encode('ascii')


class Host:
    """A Guardian port over supplied effects, never an executable entry point.

    The caller must independently admit spec and its complete source closure.
    Effects are explicit; no system process factory or transport is selected here.
    """
    def __init__(self, spec, effects, *, enroll=registration.enroll):
        self.spec, self.fx, self.enroll = spec, effects, enroll
        self.registry = Registry(spec, effects)
        self.listener = self.control = self.observer = None
        self.roles = self.enrollment = self.admission = None
        self.records, self.observations, self.raw_boot = {}, [], []
        self.rejected_observations = []
        self.receipt = self.init_bytes = None
        self.closed = self.ready_attempted = self.admit_started = False
        self.phase_deadline = None
        self.observer_fault = False
        self.requests = {}
        self.sampled = {}
        self.release_possible = False
        self.socket_close_attempted = set()
        self.observer_recorded = (0, 0, 0)

    def _within(self, deadline):
        if deadline is None or self.fx.clock() >= deadline:
            raise CustodyError('host phase deadline')

    def _phase(self, name, deadline):
        self._within(deadline)
        self.registry.phase, self.phase_deadline = name, deadline

    def _request(self, method, *args):
        phase = self.registry.phase
        maximum = 128 if phase == 'admit' else (32 if phase == 'pre_close' else 29)
        if self.observer_fault or self.requests.get(phase, 0) >= maximum:
            raise CustodyError('observer phase unavailable or request cap')
        self.requests[phase] = self.requests.get(phase, 0) + 1
        try:
            self._within(self.phase_deadline)
            result = getattr(self.observer, method)(*args)
            self._within(self.phase_deadline)
            return result
        except BaseException:
            self.observer_fault = True
            raise
        finally:
            record_observer(self)

    # The registration callable receives this constrained observer interface.
    def sample(self, pid):
        value = self._request('sample', pid)
        self.sampled[pid] = value
        self.registry.candidates.add(pid)
        self.registry.historical.add(pid)
        if len(self.registry.historical) > 256:
            raise CustodyError('sampled historical PID cap')
        return value

    def register(self, *args):
        return self._request('register', *args)

    def seal(self):
        current, raw = boot(self.registry, self.phase_deadline)
        self.raw_boot.append(raw)
        for pid in self.observer.roles.values():
            sample = self.sampled[pid]
            identity = sample['identity']
            kernel = pid_trace_kernel.read(self.registry, pid, self.phase_deadline)
            if (identity.boot_uuid != current or kernel['boot'] != current
                    or kernel['uid'] != 503 or kernel['start_seconds'] != identity.start_seconds
                    or kernel['start_microseconds'] != identity.start_microseconds):
                raise CustodyError('pre-seal independent role identity')
        return self._request('seal')

    def _factory(self, argv, env, *, deadline):
        owned = self.registry.command(argv, env, deadline=deadline)
        if argv == INVENTORY:
            original_wait = owned.wait
            def capture():
                result = original_wait()
                if self.sampled:
                    # Enrollment inventories include executable text, not UID.
                    from .registration import table
                    class Captured:
                        def wait(inner):
                            return result
                    rows = table(deadline, lambda *a, **k: Captured())
                    roots = {x['identity'].pid for x in self.sampled.values()}
                    from .held_guardian_host_census import associated
                    scoped = associated(rows, roots | self.registry.historical)
                    scoped |= {pid for pid, row in rows.items() if row[1] in roots}
                    self.registry.historical.update(scoped)
                if len(self.registry.historical) > 256:
                    raise CustodyError('scoped discoveries cap')
                return result
            owned.wait = capture
        return owned

    def _read(self, stream, cap):
        self._within(self.phase_deadline)
        return self.fx.read(stream, cap)

    def _write(self, stream, data):
        self._within(self.phase_deadline)
        if self.observer is None or stream is not self.observer.child.stdin:
            raise CustodyError('non-observer write refused')
        return self.fx.write(stream, data)

    def _pause(self, seconds):
        self._within(self.phase_deadline)
        self.fx.pause(min(seconds, max(0, self.phase_deadline - self.fx.clock())))
        self._within(self.phase_deadline)

    def _start(self, deadline):
        for key in ('observer', 'ctl', 'fake', 'fake_interpreter', 'kernel_reader'):
            self._within(deadline)
            self.fx.pin(self.spec[key], self.spec[key + '_sha256'])
        self._within(deadline)
        born = self.fx.clock()
        self.observer_limit = min(deadline - 30 + 290, born + 295)
        child = self.registry.acquire([str(self.spec['observer']), '--exact', 'd16_observer_server',
            '--ignored', '--nocapture', '--test-threads=1'],
            {'PATH': '/usr/bin:/bin', 'RUST_TEST_NOCAPTURE': '1'}, deadline, kind='observer')
        proxy = ObserverChild(child.child, self.fx.clock, lambda: self.phase_deadline, owned=child)
        self.observer = HeldObserver(proxy, read=self._read, write=self._write,
            clock=self.fx.clock, pause=self._pause, spawned_at=born, deadline=self.observer_limit,
            close_stdin=(lambda: native.close_stdin(child))
                if native.check(self.registry) else None)
        self.listener = self.fx.listener()
        self.fx.record('listener-acquired', {'socket': str(self.spec['base'] / 'control.sock')}, deadline)
        native.call(self.registry, lambda: self.listener.bind(str(self.spec['base'] / 'control.sock')))
        native.call(self.registry, lambda: self.listener.listen(1))
        native.call(self.registry, lambda: self.listener.settimeout(.05))
        args, environment = dispatcher(self.spec)
        self.release_possible = True
        return self.registry.acquire(args, environment, deadline, kind='dispatcher')

    def _accept(self, launch, deadline):
        while self.fx.clock() < deadline:
            launch.step()
            try:
                self.control, _ = native.call(self.registry, lambda: self.listener.accept())
                break
            except TimeoutError:
                continue
        if self.control is None:
            raise CustodyError('fake connection deadline')
        self.fx.record('connection-acquired', {'socket': str(self.spec['base'] / 'control.sock')}, deadline)
        self.fx.configure_socket(self.control)
        self._close_handle('listener')
        data = bytearray()
        while self.fx.clock() < deadline and b'\n' not in data:
            if not self.fx.wait_readable(self.control, deadline):
                break
            chunk = self.fx.read(self.control, 1)
            if type(chunk) is not bytes or not chunk:
                break
            data.extend(chunk)
            if len(data) >= 16384:
                raise CustodyError('ready frame cap')
        pattern = re.escape(self.spec['nonce'].encode()) + rb' ready ([1-9][0-9]{0,4})\n'
        match = re.fullmatch(pattern, bytes(data))
        if not match or not 0 < int(match[1]) < 16384:
            raise CustodyError('fake ready frame')
        self.init_length = int(match[1])
        code, out, err = launch.wait()
        reply = finite_json(out, cap=16384)
        task = reply.get('result', {}).get('task_id')
        if code != 0 or err or type(task) is not str or not re.fullmatch('[A-Za-z0-9_-]{1,64}', task):
            raise CustodyError('dispatcher handoff')
        self.task = task

    def _record_roles(self, deadline):
        registered_boot, raw = boot(self.registry, deadline)
        self.raw_boot.append(raw)
        for role, sample in self.roles.items():
            ident = sample['identity']
            kernel = pid_trace_kernel.read(self.registry, ident.pid, deadline)
            if (kernel['uid'] != 503 or kernel['pid'] != ident.pid
                    or kernel['start_seconds'] != ident.start_seconds
                    or kernel['start_microseconds'] != ident.start_microseconds
                    or kernel['boot'] != ident.boot_uuid or ident.boot_uuid != registered_boot
                    or sample['path'] != str(self.spec['fake_interpreter' if role == 'fake' else 'ctl'])
                    or kernel['parent'] != sample['ppid']):
                raise CustodyError('independent kernel role identity')
            self.records[role] = dict(uid=503, pid=ident.pid, ppid=sample['ppid'],
                pgid=sample['pgid'], session=sample['session'], executable=sample['path'],
                boot=ident.boot_uuid, start_seconds=ident.start_seconds,
                start_microseconds=ident.start_microseconds)
        self.registry.historical.update(x['pid'] for x in self.records.values())
        self.sealed_hash = hashlib.sha256(packed(self.records)).hexdigest()
        tokens = {k: hashlib.sha256(packed(v)).hexdigest() for k, v in self.records.items()}
        enrollment = Enrollment(registered_boot, tokens['fake'], tokens['writer'], tokens['owner'])
        if self.enrollment is not None and self.enrollment != enrollment:
            raise CustodyError('registered role record changed')
        self.enrollment = self.enrollment or enrollment

    def admit(self, deadline):
        if self.admit_started or self.spec.get('mode') != 'output-control':
            raise CustodyError('admission one-shot or mode')
        self.admit_started = True
        self._phase('admit', deadline)
        launch = self._start(deadline)
        self._accept(launch, deadline)
        self.roles = self.enroll(self, self.control, self.spec['ctl'], self.spec['fake'],
            self.spec['base'] / 'state', deadline, self._factory)
        if set(self.roles) != {'owner', 'writer', 'fake'}:
            raise CustodyError('registration roles')
        self._record_roles(deadline)
        self.readiness_census = live_census(self.registry, self.roles, deadline)
        self._within(deadline)
        binding = self.fx.corroborate(self.spec['base'] / 'state' / 'store.sqlite3',
            self.spec['base'], self.task, self.roles['owner']['identity'], self.roles['fake']['identity'])
        self._within(deadline)
        baseline = self.fx.checkpoint(self.spec['base'], binding, self.roles)
        self._within(deadline)
        self.init_bytes = baseline['stdout']['data']
        if (len(self.init_bytes) != self.init_length or baseline['stderr']['data']
                or baseline['stdout_offset'] != self.init_length or baseline['stderr_offset'] != 0
                or baseline['stdout']['length'] != self.init_length
                or baseline['stderr']['length'] != 0):
            raise CustodyError('initial output differs')
        lines = self.init_bytes[:-1].split(b'\n') if self.init_bytes.endswith(b'\n') else []
        frame = finite_json(lines[0], cap=16384) if len(lines) == 1 else {}
        if frame.get('type') != 'system' or frame.get('subtype') != 'init':
            raise CustodyError('initial output frame differs')
        self.fx.write_init(self.init_bytes)
        self._within(deadline)
        keys = ('database_identity', 'ownership_phase', 'ownership_revision', 'lifecycle_revision',
                'stdout_offset', 'stderr_offset')
        compact = {k: baseline[k] for k in keys}
        compact.update({s: {k: baseline[s][k] for k in ('device', 'inode', 'length', 'sha256')}
                        for s in ('stdout', 'stderr')})
        self.receipt = packed(dict(schema='d16-held-ready-v1', case_nonce=self.spec['nonce'],
            registered_boot=self.enrollment.boot, sealed_registration_sha256=self.sealed_hash,
            roles=self.records, binding=binding, init_length=self.init_length, baseline=compact))
        if len(self.receipt) > 16384 or self.observer_fault or self.observer.pending_helpers:
            raise CustodyError('ready receipt or observer incomplete')
        self._within(deadline)
        self.fx.write_ready(self.receipt)
        self._within(deadline)
        self.admission = Admission(self.enrollment)
        return self.admission

    def ready(self, admission, ready_at, deadline):
        return ready_notification(self, admission, ready_at, deadline)

    def read_input(self, deadline):
        self._within(deadline)
        try:
            if not self.fx.wait_readable(self.fx.stdin, deadline):
                return Input('timeout')
            self._within(deadline)
            value = self.fx.read(self.fx.stdin, 1)
            self._within(deadline)
            if type(value) is not bytes or len(value) > 1:
                return Input('error')
            return Input('eof' if value == b'' else 'data')
        except Exception:
            return Input('error')

    def _same(self, enrollment):
        if enrollment is not self.enrollment or enrollment is None:
            raise CustodyError('original enrollment unavailable')

    def pre_close(self, enrollment, deadline):
        self._same(enrollment)
        self._phase('pre_close', deadline)
        before, raw = boot(self.registry, deadline)
        self.raw_boot.append(raw)
        self.pre_close_census = live_census(self.registry, self.roles, deadline)
        for role, original in self.roles.items():
            if self.sample(original['identity'].pid) != original:
                raise CustodyError('pre-close original identity')
        self._record_roles(deadline)
        if before != enrollment.boot or self.enrollment != enrollment:
            raise CustodyError('pre-close registration changed')
        self._within(deadline)
        return PreClose(self.fx.clock())

    def close_fake(self):
        native.call(self.registry, lambda: None)
        if self.closed:
            raise CustodyError('cooperative close already attempted')
        self.closed = True
        owned = self.control is not None
        errors = []
        for name in ('control', 'listener'):
            handle = getattr(self, name)
            if handle is not None:
                try:
                    self._close_handle(name)
                except Exception as exc:
                    errors.append(exc)
        if errors:
            raise CustodyError('original socket close unresolved') from errors[0]
        if owned:
            return FakeClose('closed')
        return FakeClose('unresolved' if self.release_possible else 'known_not_owned')

    def _close_handle(self, name):
        if name in self.socket_close_attempted:
            raise CustodyError('original socket close already attempted')
        self.socket_close_attempted.add(name)
        native.call(self.registry, lambda: getattr(self, name).close())
        setattr(self, name, None)

    def observe(self, role, enrollment, deadline):
        self._same(enrollment)
        if role not in ('fake', 'writer', 'owner'):
            raise CustodyError('role vocabulary')
        self._phase(role, deadline)
        for attempt in range(29):
            self._within(deadline)
            before_boot, before = boot(self.registry, deadline)
            start = self.fx.clock_ns()
            status = self._request('observe', role)
            end = self.fx.clock_ns()
            after_boot, after = boot(self.registry, deadline)
            exchange = self.observer.exchanges[-1]
            pin = dict(case_id=self.spec['nonce'], observer_sha256=self.spec['observer_sha256'],
                sealed_registration_sha256=self.sealed_hash, role=role,
                identity={k: v for k, v in self.records[role].items() if k != 'uid'})
            bracket = {k: pin[k] for k in ('case_id', 'observer_sha256', 'sealed_registration_sha256')}
            bracket.update(before=before, after=after, exchange=dict(start_ns=start, end_ns=end,
                request=exchange['request'], reply=exchange['reply']))
            decoded = observation_evidence(self, pin, bracket, status, deadline)
            if before_boot != enrollment.boot or after_boot != enrollment.boot:
                raise CustodyError('observation boot mismatch')
            if status == 'dead' and decoded['status'] == 'observed_absent':
                return Observation(role, enrollment.boot, getattr(enrollment, role),
                    decoded['start_ns'] / 1e9, decoded['end_ns'] / 1e9, 'dead', False)
            if status not in ('matching', 'exited'):
                raise CustodyError('adverse role observation')
            if attempt < 28:
                self.fx.pause(min(.35, max(0, deadline - self.fx.clock())))
        raise CustodyError('ordered role observation exhausted')

    def final_census(self, enrollment, deadline):
        self._phase('final', deadline)
        if enrollment is None:
            if self.release_possible or self.listener is not None or self.control is not None:
                raise CustodyError('no-acquisition proof unavailable')
            current, self.zero_evidence = unacquired_census(self.registry, deadline)
            return FinalCustody(current, True, True, True, self.fx.clock(), True)
        self._same(enrollment)
        self.final_evidence = census(self.registry, self.roles, enrollment.boot, deadline)
        self._within(deadline)
        return FinalCustody(enrollment.boot, True, True, True, self.fx.clock())

    def settle_owned(self, deadline):
        if deadline is not None:
            self.phase_deadline = deadline
            if self.observer is not None:
                try:
                    self.observer.close()
                except Exception:
                    self.observer_fault = True
                try:
                    record_observer(self)
                except Exception:
                    self.observer_fault = True
            for owned in self.registry.originals:
                if owned.kind == 'observer' and self.observer is not None:
                    continue
                if native.check(self.registry) and owned.input_unresolved:
                    continue
                owned.deadline = deadline
                try:
                    if not owned.stdin_close_attempted:
                        owned.stdin_close_attempted = True
                        if native.check(self.registry):
                            native.close_stdin(owned)
                        else:
                            owned.child.stdin.close()
                        owned.stdin_closed = True
                    owned.wait()
                except Exception:
                    owned.failed = True
                try:
                    record_owned(owned, deadline)
                except Exception:
                    owned.failed = True
        complete = all(x.complete and x.stdin_closed for x in self.registry.originals
                       if x.kind != 'observer' or self.observer is None)
        clean = not any(x.failed for x in self.registry.originals)
        if self.observer is not None:
            complete &= (self.observer.stdout_eof and self.observer.stderr_eof
                         and self.observer.wait_result is not None and self.observer.stdin_closed)
            clean &= not self.observer_fault and not self.observer.errors
        if native.check(self.registry) and self.observer is not None:
            original = next((x for x in self.registry.originals if x.kind == 'observer'), None)
            complete &= original is not None and native.settled(original, self.observer.wait_result)
        return OwnedCustody(bool(complete), bool(clean), self.fx.clock())

    def retained_evidence(self):
        return retained_snapshot(self)
