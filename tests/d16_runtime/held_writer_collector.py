"""Injected original-child collector for a held private writer; no live entry."""
from copy import deepcopy
from dataclasses import dataclass
import json
import hashlib
import re
from types import MappingProxyType
from .pid_trace_host import Refusal
from .pid_trace_observer import PS
from .pid_trace_observations import parse_census
from .pid_trace_kernel import argv as kernel_argv
from .pid_trace_transport import HostTransport
from .held_writer_native_wait import NativeWait

PREFIX = ('/usr/bin/sudo', '-n', '/usr/bin/fs_usage', '-w', '-t', '5')


class _NsClock:
    def __init__(self, now_ns):
        if not callable(now_ns):
            raise Refusal('collector_ns_clock_required')
        self.read = now_ns
        self.last = None
        self.error = None

    def stamp(self):
        if self.error is not None:
            raise Refusal('collector_ns_clock_invalid')
        try:
            value = self.read()
            if (type(value) is not int or not 0 < value <= 2**63-1
                    or (self.last is not None and value < self.last)):
                raise Refusal('collector_ns_clock_invalid')
            self.last = value
            return value
        except (Exception, KeyboardInterrupt) as exc:
            self.error = str(exc)[:512]
            raise Refusal('collector_ns_clock_invalid') from exc


class CapturedTransport(HostTransport):
    """Capture original pipes without calibration event delivery."""
    def __init__(self, config, *, popen, selector_factory, clock, reader,
                 set_blocking, writer, pause, journal, raw_sink, original_waiter, now_ns):
        super().__init__(config, popen=popen, selector_factory=selector_factory,
                         clock=clock, reader=reader, set_blocking=set_blocking,
                         writer=writer, pause=pause, journal=journal,
                         raw_sink=raw_sink)
        if not callable(original_waiter):
            raise Refusal('collector_original_waiter_required')
        self.now_ns = now_ns
        self.ns_clock = _NsClock(now_ns)
        self.original_waiter = original_waiter
        self.wait_uncertain = {}
        self.capture_service = None
        self.drain_failed_trace_sink = False
        self.trace_sink_error = None
        self._original_raw_sink = raw_sink
        if raw_sink is not None:
            self.raw_sink = self._persist_raw

    def _persist_raw(self, name, prefix):
        # Only a failure inside the trace persistence callback is drainable.
        # Selector, setup and pipe-read errors retain the stop policy.
        if not self.drain_failed_trace_sink or not name.startswith('trace_'):
            return self._original_raw_sink(name, prefix)
        if self.trace_sink_error is not None:
            return
        try:
            return self._original_raw_sink(name, prefix)
        except (Exception, KeyboardInterrupt) as exc:
            self.trace_sink_error = dict(type=type(exc).__name__, message=str(exc)[:512])
            self.loss = self.loss or 'raw_sink_failed'

    def _pump(self, deadline):
        if self.capture_service is not None:
            self.capture_service(deadline)
        return super()._pump(deadline)

    def _queue(self, event):
        return None

    def _read(self, role, suffix, stream):
        before = self.registry[role]['eof'][suffix]
        try:
            return super()._read(role, suffix, stream)
        finally:
            if not before and self.registry[role]['eof'][suffix]:
                try:
                    self.registry[role].setdefault('eof_ns', {})[suffix] = self.ns_clock.stamp()
                except Refusal:
                    self.loss = self.loss or 'collector_ns_clock_invalid'
                    raise

    def waits(self):
        for role, record in self.registry.items():
            if record['wait'] is not None or role in self.wait_uncertain:
                continue
            try:
                status = self.original_waiter(record['process'])
                if status is not None and type(status) is not int:
                    raise Refusal('collector_original_wait_status')
            except (Exception, KeyboardInterrupt) as exc:
                self.wait_uncertain[role] = str(exc)
                self.loss = self.loss or 'collector_original_wait_unknown'
                continue
            if status is not None:
                record['wait'] = status
                # Preserve the actual original status even if its timestamp refuses.
                try:
                    record['wait_ns'] = self.ns_clock.stamp()
                except Refusal:
                    self.loss = self.loss or 'collector_ns_clock_invalid'
                self.journal(dict(event='wait', role=role, status=status))
        return {role: record['wait'] for role, record in self.registry.items()}


@dataclass(frozen=True)
class Result:
    """Serialized immutable evidence; decisions remain independent."""
    attempted: bool
    creation_attempted: bool
    acquired: bool
    bound: bool
    raw_valid: bool
    metadata_valid: bool
    custody_settled: bool
    ready_adverse: bool
    evidence_json: str


@dataclass(frozen=True)
class PendingWitness:
    pid: int
    raw_wait: tuple


@dataclass(frozen=True)
class BindingTurn:
    attempt: int
    first_serial: int
    last_serial: int
    candidate_start: int
    candidate_end: int
    outcome: str
    pending: PendingWitness | None
    acceptance_clock: object
    acceptance_ns: int | None
    deadline: object
    diagnostics: tuple


@dataclass(frozen=True)
class FinalAcceptance:
    first_serial: int
    last_serial: int
    clock: object
    deadline: object
    metadata_settled: bool
    settled: bool
    diagnostics: tuple
    trace_loss: str | None
    metadata_loss: str | None
    trace_journal_failed: bool
    metadata_journal_failed: bool
    clock_error: str | None
    metadata_valid: bool
    capture_failed: bool


class Collector:
    def __init__(self, *, trace_io, metadata_io, observer, clock, now_ns, journal, original_bindings=None):
        if (not isinstance(trace_io, CapturedTransport)
                or not isinstance(metadata_io, CapturedTransport) or trace_io is metadata_io):
            raise Refusal('collector_requires_independent_transports')
        if trace_io.now_ns is not now_ns or metadata_io.now_ns is not now_ns:
            raise Refusal('collector_requires_shared_ns_clock')
        self.original_bindings = original_bindings
        if original_bindings is not None:
            self.binding_turns = ()
            self.final_acceptance = None
        self.input_uncertain = False
        self.metadata_inputs = {}
        from .held_writer_owned_metadata_identity import OwnedMetadataIdentityTransport
        if isinstance(metadata_io, OwnedMetadataIdentityTransport) and original_bindings is None:
            raise Refusal('collector_original_binding_required')
        if original_bindings is not None:
            from .held_writer_collector_original_receipts import OriginalReceiptTransport
            from .held_writer_owned_metadata_identity import OwnedMetadataIdentityTransport
            if type(trace_io) is not OriginalReceiptTransport or type(metadata_io) is not OwnedMetadataIdentityTransport:
                raise Refusal('collector_actual_original_transport')
            self.validate_original_bindings(trace_io, metadata_io, original_bindings, now_ns)
        self.ns_clock = _NsClock(now_ns)
        trace_io.ns_clock = metadata_io.ns_clock = self.ns_clock
        self.trace, self.meta, self.observer = trace_io, metadata_io, observer
        self.config = MappingProxyType({'kernel_reader': metadata_io.config.get('kernel_reader')})
        self.clock, self.journal = clock, journal
        self.attempted = self.bound = self.settled = False
        self.creation_attempted = False
        self.metadata_valid = True
        self.admission = None
        self.chain, self.candidates, self.diagnostics = [], [], []
        self.binding_attempts = 0
        self.start_ns = None
        self.start_post_ns = None
        self.ready_ns = None
        self.turn_growing = False
        self.binding_active = False
        self.final_census = None
        self.capture_failed = False
        self.convergence = []
        self.trace.drain_failed_trace_sink = True
        self.meta.capture_service = self._service

    @staticmethod
    def validate_original_bindings(trace, meta, binding, now_ns):
        from .held_writer_collector_original_receipts import OriginalReceiptTransport
        from .held_writer_owned_metadata_identity import OwnedMetadataIdentityTransport
        if type(trace) is not OriginalReceiptTransport or type(meta) is not OwnedMetadataIdentityTransport:
            raise Refusal('collector_actual_original_transport')
        if (type(binding) is not dict or set(binding) != {'guard', 'now_ns', 'trace', 'meta'}
                or binding['now_ns'] is not now_ns
                or not callable(getattr(binding['guard'], 'call', None))
                or not callable(getattr(binding['guard'], 'check', None))):
            raise Refusal('collector_original_binding_required')
        for name, transport in (('trace', trace), ('meta', meta)):
            names = ('_wait_factory', '_native_reader') + (() if name == 'trace' else
                ('_metadata_query', '_census_query'))
            row = binding[name]
            if (type(row) is not dict or set(row) != set(names)
                    or any(not callable(row[key]) or getattr(transport, key) is not row[key]
                           for key in names)):
                raise Refusal('collector_original_callback_binding')

    @property
    def registry(self):
        return {**self.meta.registry, **self.trace.registry}

    def waits(self):
        return {**self.meta.waits(), **self.trace.waits()}

    def _diagnostic(self, reason):
        if len(self.diagnostics) < 16:
            self.diagnostics.append(str(reason)[:512])

    def metadata(self, argv, deadline, *, input_data=None):
        if self.original_bindings is not None:
            self.original_bindings['guard'].check()
            if self.input_uncertain:
                raise Refusal('collector_metadata_input_uncertain')
        allowed = tuple(argv) == PS
        reader = self.meta.config.get('kernel_reader')
        if reader and tuple(argv) == tuple(kernel_argv(reader)):
            allowed = (isinstance(input_data, bytes) and input_data.endswith(b'\n')
                       and input_data[:-1].isdigit() and not input_data.startswith(b'0'))
        elif input_data is not None:
            allowed = False
        if not allowed:
            raise Refusal('collector_metadata_not_closed')
        if self.original_bindings is not None:
            if input_data is not None and (type(input_data) is not bytes
                    or not 2 <= len(input_data) <= 11
                    or re.fullmatch(rb'[1-9][0-9]{0,9}\n', input_data) is None
                    or int(input_data[:-1]) > 2**31-1):
                raise Refusal('collector_kernel_pid_bytes')
            pinned = [tuple(value) for value in self.meta.config.get('metadata_argv', ())]
            authorize = getattr(self.meta.observer, 'authorize', None)
            if tuple(argv) not in pinned and not (authorize and authorize(argv, self.meta)):
                raise Refusal('metadata_argv_not_pinned')
        if self.binding_active and self.meta.metadata_serial >= 112:
            raise Refusal('collector_binding_metadata_cap')
        self._service(deadline)
        try:
            if self.original_bindings is not None and input_data is not None:
                return self._original_input(tuple(argv), deadline, input_data)
            return self.meta.metadata(tuple(argv), deadline, input_data=input_data)
        except BaseException as exc:
            self.metadata_valid = False
            self._diagnostic(exc)
            raise
        finally:
            self._service(deadline)

    def _original_input(self, argv, deadline, data):
        io = self.meta
        if io.metadata_role is not None:
            io._settle_metadata(deadline)
            raise Refusal('previous_metadata_command_settled')
        if io.clock() >= deadline or io.metadata_serial >= 256:
            raise Refusal('metadata_deadline_or_cap')
        io.metadata_serial += 1
        serial = io.metadata_serial
        role = 'metadata_'+str(serial)
        io.metadata_role = role
        self.input_uncertain = True
        io._start(role, argv, control=True)
        stream = io.registry[role]['process'].stdin
        call = self.original_bindings['guard'].call
        fd = call(stream.fileno)
        io.set_blocking(fd, False)
        written = io.writer(fd, data)
        if type(written) is not int or written != len(data):
            raise Refusal('metadata_partial_input')
        call(stream.close)
        if serial in self.metadata_inputs:
            raise Refusal('collector_metadata_input_serial_reused')
        self.metadata_inputs[serial] = data
        self.input_uncertain = False
        record = io._settle_metadata(deadline)
        if record['wait'] != 0 or io.loss or io.journal_failed or io.raw[role+'_stderr']:
            raise Refusal('metadata_status_or_capture')
        return bytes(io.raw[role+'_stdout'])

    def _service(self, deadline, *, blocking=False):
        if self.original_bindings is not None:
            self.original_bindings['guard'].check()
        if self.trace.registry and not self.capture_failed:
            try:
                self.trace._pump(deadline if blocking else min(deadline, self.clock()))
            except (Exception, KeyboardInterrupt) as exc:
                self.capture_failed = True
                self.trace.loss = self.trace.loss or 'collector_capture_failed'
                self._diagnostic(exc)
        if self.original_bindings is not None:
            self.original_bindings['guard'].check()

    def start(self, admission):
        if self.attempted:
            raise Refusal('collector_one_shot')
        # Consume permission before validation or attempted acquisition.
        self.attempted = True
        self.admission = deepcopy(admission)
        a = self.admission
        if not isinstance(a, dict):
            self._diagnostic('preflight_refused_original_registry_absent' if not self.trace.registry
                             else 'preflight_refused_original_registry_present')
            raise Refusal('collector_admission')
        writer, supervisor = a.get('writer', {}), a.get('supervisor', {})
        pid = writer.get('pid') if isinstance(writer, dict) else None
        def valid_identity(row):
            return (isinstance(row, dict)
                and set(row) == {'pid', 'ppid', 'uid', 'birth', 'boot', 'path', 'alive'}
                and type(row['pid']) is int and 0 < row['pid'] <= 2**31-1
                and type(row['ppid']) is int and 0 <= row['ppid'] <= 2**31-1
                and type(row['uid']) is int and row['uid'] == 503
                and row['alive'] is True and row['boot'] == a.get('boot')
                and isinstance(row['birth'], list) and len(row['birth']) == 2
                and all(type(v) is int for v in row['birth'])
                and row['birth'][0] > 0 and 0 <= row['birth'][1] < 1_000_000
                and isinstance(row['path'], str) and row['path'].startswith('/')
                and '\x00' not in row['path'])
        ready = a.get('ready_ns')
        if (not valid_identity(writer) or not valid_identity(supervisor)
                or not isinstance(a.get('case'), str) or not a['case'].startswith('/')
                or not isinstance(a.get('boot'), str) or not a['boot']
                or a.get('checkpoint_ok') is not True or a.get('keeper_open') is not True
                or type(ready) is not int or not 0 < ready <= 2**63-1-60_000_000_000
                or a.get('permission') != dict(case=a['case'], boot=a['boot'], writer_pid=pid)
                or self.trace.registry or self.meta.registry):
            self._diagnostic('preflight_refused_original_registry_absent' if not self.trace.registry
                             else 'preflight_refused_original_registry_present')
            raise Refusal('collector_admission')
        self.ready_ns = ready
        self.start_ns = self.ns_clock.stamp()
        if not ready <= self.start_ns < ready+30_000_000_000:
            self._diagnostic('collector_admission_time')
            raise Refusal('collector_admission_time')
        self.observer.boot = a['boot']
        try:
            self.creation_attempted = True
            self.trace._start('trace', (*PREFIX, str(pid)))
            self.start_post_ns = self.ns_clock.stamp()
            if not self.start_ns <= self.start_post_ns < ready+30_000_000_000:
                self.trace.loss = self.trace.loss or 'collector_start_late'
                raise Refusal('collector_start_late')
            self.journal(dict(event='collector_attempt', start_ns=self.start_ns,
                              writer_pid=pid, boot=a['boot']))
        except BaseException as exc:
            self._diagnostic(exc)
            raise

    def _root(self, rows, deadline):
        pin = self.admission['supervisor']
        row = next((r for r in rows if r['pid'] == pin['pid']), None)
        if row is None or self.observer._identity(self, row, deadline) != pin:
            raise Refusal('collector_supervisor_changed')

    @staticmethod
    def _same_original(old, new):
        keys = ('pid', 'ppid', 'uid', 'birth', 'boot')
        return all(old.get(k) == new.get(k) for k in keys)

    def _remember_identity(self, identity):
        # Record the actual probe even when it proves a refusal.
        prior = [r for r in self.candidates
                 if r.get('pid') == identity['pid'] and 'birth' in r]
        self.candidates.append(deepcopy(identity))
        for old in prior:
            if not self._same_original(old, identity):
                raise Refusal('collector_candidate_reused')
            if old['path'] != identity['path'] and not (
                    old['path'] == '/usr/bin/sudo'
                    and identity['path'] == '/usr/bin/fs_usage'):
                raise Refusal('collector_candidate_changed')

    def _chain_identity(self, row, rows, deadline, *, allow_growth):
        before = self.observer._record(self, row, deadline)
        self._remember_identity(before)
        census = parse_census(self.metadata(PS, deadline))
        old_children = {r['pid'] for r in rows if r['ppid'] == row['pid']}
        children = [r for r in census if r['ppid'] == row['pid']]
        for child in [r for r in rows if r['ppid'] == row['pid']]+children:
            self.candidates.append(dict(child, unresolved=True))
        new_children = {r['pid'] for r in children}
        if len(old_children) > 1 or len(new_children) > 1:
            raise Refusal('collector_chain_branch')
        after_row = next((r for r in census if r['pid'] == row['pid']), None)
        if after_row is None:
            raise Refusal('collector_identity_disappeared')
        after = self.observer._record(self, after_row, deadline)
        self._remember_identity(after)
        if not self._same_original(before, after):
            raise Refusal('collector_identity_reused')
        if (old_children or new_children) and after['path'] == '/usr/bin/fs_usage':
            raise Refusal('collector_chain_branch')
        if old_children != new_children:
            if (allow_growth and not old_children and len(new_children) == 1
                    and before['path'] == after['path'] == '/usr/bin/sudo'):
                self.turn_growing = True
            else:
                raise Refusal('collector_chain_edges_changed')
        if before != after:
            if (before['uid'] != 0 or before['path'] != '/usr/bin/sudo'
                    or after['path'] != '/usr/bin/fs_usage'
                    or any(r['ppid'] == row['pid'] for r in rows+census)):
                raise Refusal('collector_identity_changed')
            self.convergence.append('kernel_corroborated_terminal_exec')
        return after

    def _pending_witness(self):
        if self.original_bindings is None:
            return None
        from .held_writer_collector_original_receipts import OriginalReceiptTransport
        io = self.trace
        callback = io.original_waiter
        waiter = io.retained_waiters.get('trace')
        receipt = io._receipts.get('trace')
        record = io.registry.get('trace')
        child = io.retained_originals.get('trace')
        if (getattr(callback, '__self__', None) is not io
                or getattr(callback, '__func__', None) is not OriginalReceiptTransport._original_wait
                or '_original_wait' in vars(io)
                or type(waiter) is not NativeWait or child is None or record is None
                or receipt is None or waiter.original is not child
                or record['process'] is not child
                or waiter is not io._waiter_bindings.get('trace')
                or waiter.pid != child.pid or record['pid'] != child.pid
                or type(waiter.raw_result) is not tuple
                or len(waiter.raw_result) != 2
                or any(type(v) is not int for v in waiter.raw_result)
                or waiter.raw_result != (0, 0) or waiter.returncode is not None
                or child.returncode is not None or waiter._busy
                or waiter._refusal is not None or receipt['raw_wait'] is not None
                or receipt['returncode'] is not None
                or io.acquisition_unknown or 'trace' in io.wait_uncertain
                or 'trace' in io._wait_unknown):
            raise Refusal('collector_pending_original_witness')
        return PendingWitness(child.pid, (0, 0))

    def bind(self, deadline):
        if not self.trace.registry.get('trace') or self.bound or self.start_ns is None:
            raise Refusal('collector_binding_state')
        end = min(deadline, self.start_ns/1e9+2.5)
        self.binding_active = True
        while (self.binding_attempts < 3 and self.clock() < end
               and self.ns_clock.stamp() < self.start_ns+2_500_000_000):
            self.binding_attempts += 1
            self.turn_growing = False
            before_commands = self.meta.metadata_serial
            candidate_start = len(self.candidates)
            turn_outcome, pending = 'unresolved', None
            acceptance_clock = acceptance_ns = None
            try:
                if self.meta.metadata_role is not None:
                    self.meta._settle_metadata(end)
                    self._diagnostic('previous_metadata_original_settled_binding_turn_consumed')
                    turn_outcome = 'previous_metadata_settled'
                    continue
                if self.meta.metadata_serial >= 112:
                    raise Refusal('collector_binding_metadata_cap')
                if self.trace.waits().get('trace') is not None:
                    raise Refusal('collector_trace_waited_before_binding')
                rows = self.observer._census(self, end)
                self._root(rows, end)
                by_pid = {r['pid']: r for r in rows}
                current, found = self.trace.registry['trace']['pid'], []
                while current in by_pid and len(found) < 4:
                    row = by_pid[current]
                    self.candidates.append(dict(row, unresolved=True))
                    identity = self._chain_identity(row, rows, end, allow_growth=len(found) < 3)
                    if (identity['uid'] != 0 or identity['path'] not in
                            ('/usr/bin/sudo', '/usr/bin/fs_usage')):
                        raise Refusal('collector_chain_identity')
                    if not found and (identity['ppid'] != self.admission['supervisor']['pid']
                                      or identity['path'] != '/usr/bin/sudo'):
                        raise Refusal('collector_root_edge')
                    if any(i['pid'] == current for i in found):
                        raise Refusal('collector_chain_cycle')
                    found.append(identity)
                    children = [r['pid'] for r in rows if r['ppid'] == current]
                    if len(children) > 1 or (children and identity['path'] == '/usr/bin/fs_usage'):
                        raise Refusal('collector_chain_branch')
                    if not children:
                        break
                    current = children[0]
                if not found:
                    raise Refusal('collector_original_missing_from_census')
                final = self.observer._census(self, end)
                self._root(final, end)
                final_map = {r['pid']: r for r in final}
                growing = False
                for i, identity in enumerate(found):
                    row = final_map.get(identity['pid'])
                    if row is None:
                        raise Refusal('collector_chain_disappeared')
                    after = self._chain_identity(row, final, end,
                        allow_growth=i == len(found)-1 and len(found) < 4)
                    if not self._same_original(identity, after):
                        raise Refusal('collector_chain_reused')
                    if after != identity:
                        if i != len(found)-1 or identity['path'] != '/usr/bin/sudo' or after['path'] != '/usr/bin/fs_usage':
                            raise Refusal('collector_chain_changed')
                        growing = True
                    children = [r for r in final if r['ppid'] == identity['pid']]
                    expected = [r['pid'] for r in found if r['ppid'] == identity['pid']]
                    if [r['pid'] for r in children] != expected:
                        if (i == len(found)-1 and identity['path'] == '/usr/bin/sudo'
                                and len(children) == 1 and len(found) < 4):
                            self.candidates.append(dict(children[0], unresolved=True))
                            growing = True
                        else:
                            raise Refusal('collector_chain_edges_changed')
                if self.trace.waits().get('trace') is not None:
                    raise Refusal('collector_trace_waited_during_binding')
                pending = self._pending_witness()
                if growing or self.turn_growing or found[-1]['path'] != '/usr/bin/fs_usage':
                    self.convergence.append('collector_binding_convergence_turn')
                    turn_outcome = 'convergence'
                    continue
                if not 2 <= len(found) <= 4:
                    raise Refusal('collector_chain_length')
                acceptance_clock = self.clock()
                acceptance_expired = acceptance_clock >= end
                if not acceptance_expired:
                    acceptance_ns = self.ns_clock.stamp()
                if acceptance_expired or acceptance_ns >= self.start_ns+2_500_000_000:
                    raise Refusal('collector_binding_deadline')
                turn_outcome = 'accepted'
                self.chain, self.bound = found, True
                self.binding_active = False
                return deepcopy(found)
            except (Exception, KeyboardInterrupt) as exc:
                turn_outcome = 'refused'
                self._diagnostic(exc)
                raise
            finally:
                if self.original_bindings is not None:
                    self.binding_turns += (BindingTurn(self.binding_attempts,
                        before_commands+1, self.meta.metadata_serial, candidate_start,
                        len(self.candidates), turn_outcome, pending, acceptance_clock,
                        acceptance_ns, end, tuple(self.diagnostics)),)
                if self.meta.metadata_serial > 112 or self.meta.metadata_serial-before_commands > 112:
                    self.metadata_valid = False
                    raise Refusal('collector_binding_metadata_cap')
        self._diagnostic('collector_binding_unresolved')
        raise Refusal('collector_binding_unresolved')

    def collect(self, deadline):
        if self.ready_ns is None or not self.trace.registry.get('trace'):
            raise Refusal('collector_not_admitted')
        end = min(deadline, self.ready_ns/1e9+60)
        while self.clock() < end and self.ns_clock.stamp() < self.ready_ns+60_000_000_000:
            self._service(end, blocking=True)
            if self.capture_failed:
                raise Refusal('collector_capture_failed')
            record = self.trace.registry.get('trace')
            if record and record['wait'] is not None and all(record['eof'].values()):
                return
        raise Refusal('collector_pipe_window_expired')

    def finalize(self, deadline):
        if self.original_bindings is not None and self.input_uncertain:
            raise Refusal('collector_metadata_input_uncertain')
        if self.admission is None or self.clock() >= deadline:
            raise Refusal('collector_final_deadline')
        self.binding_active = False
        if self.meta.metadata_role is not None:
            self.meta._settle_metadata(deadline)
            self._diagnostic('previous_metadata_original_settled_before_final_census')
        self.binding_active = False
        final_first_serial = self.meta.metadata_serial+1
        rows = self.observer._census(self, deadline)
        self.final_census = deepcopy(rows)
        if self.clock() >= deadline:
            raise Refusal('collector_final_deadline')
        known = {r['pid'] for r in self.candidates}
        if any(r['pid'] in known or r['ppid'] in known for r in rows):
            raise Refusal('collector_known_member_or_descendant_present')
        record = self.trace.registry.get('trace')
        metadata_settled = self.meta.custody_settled()
        final_clock = self.clock()
        self.settled = bool(final_clock < deadline and self.bound and record and record['wait'] is not None
            and all(record['eof'].values()) and metadata_settled
            and self.ns_clock.error is None
            and not self.meta.journal_failed and not self.trace.journal_failed)
        if self.original_bindings is not None:
            self.final_acceptance = FinalAcceptance(final_first_serial,
                self.meta.metadata_serial, final_clock, deadline,
                metadata_settled, self.settled, tuple(self.diagnostics),
                self.trace.loss, self.meta.loss, self.trace.journal_failed,
                self.meta.journal_failed, self.ns_clock.error,
                self.metadata_valid, self.capture_failed)
        return self.settled

    def result(self):
        record = self.trace.registry.get('trace')
        raw = {k: bytes(v).hex() for k, v in self.trace.raw.items()}
        receipt = None if record is None else {k: deepcopy(record.get(k)) for k in
            ('pid', 'argv', 'wait', 'wait_ns', 'eof', 'eof_ns')}
        evidence = dict(creation_attempted=self.creation_attempted, admission=self.admission, start_ns=self.start_ns, start_post_ns=self.start_post_ns,
                        timing_error=self.ns_clock.error, original=receipt,
                        raw_hex=raw, raw_lengths={k: len(v) for k, v in self.trace.raw.items()},
                        raw_sha256={k: hashlib.sha256(v).hexdigest() for k, v in self.trace.raw.items()}, candidates=self.candidates, chain=self.chain,
                        final_census=self.final_census, diagnostics=self.diagnostics,
                        convergence=self.convergence, trace_wait_uncertain=self.trace.wait_uncertain,
                        metadata_wait_uncertain=self.meta.wait_uncertain,
                        trace_sink_error=self.trace.trace_sink_error,
                        trace_loss=self.trace.loss, metadata_loss=self.meta.loss)
        if self.original_bindings is not None:
            evidence['input_uncertain'] = self.input_uncertain
            evidence['trace_originals'] = self.trace.receipts()
            evidence['metadata_originals'] = self.meta.receipts()
        evidence_end = None if self.ready_ns is None else self.ready_ns+60_000_000_000
        timely = bool(record and evidence_end is not None
                      and type(self.start_ns) is int and type(self.start_post_ns) is int
                      and self.ready_ns <= self.start_ns <= self.start_post_ns < self.ready_ns+30_000_000_000
                      and type(record.get('wait_ns')) is int and self.start_ns <= record['wait_ns'] < evidence_end
                      and set(record.get('eof_ns', {})) == set(record['eof'])
                      and all(type(v) is int and self.start_ns <= v < evidence_end for v in record['eof_ns'].values()))
        raw_valid = bool(self.ns_clock.error is None and timely and record['wait'] == 0 and all(record['eof'].values())
                         and not self.trace.loss and not self.trace.journal_failed
                         and not self.trace.raw.get('trace_stderr'))
        return Result(self.attempted, self.creation_attempted, record is not None, self.bound, raw_valid,
                      self.ns_clock.error is None and self.metadata_valid and not self.meta.loss and not self.meta.journal_failed,
                      self.settled, bool(self.diagnostics) or not raw_valid,
                      json.dumps(evidence, sort_keys=True))
