"""Closed two-subject original metadata admission; no selected runtime effects."""
from copy import deepcopy

from .held_writer_collector import _NsClock
from .held_writer_native_wait import NativeWait
from .held_writer_owned_metadata_identity import OwnedMetadataIdentityTransport
from .held_writer_sampler_system import SamplerSystem
from .pid_trace_host import Refusal
from .pid_trace_kernel import argv as kernel_argv, decode
from .pid_trace_observer import PS
from .pid_trace_observations import parse_census


class FreshAdmission:
    """One separately owned fixed-order capture of two enrolled identities."""
    _check_interruption = SamplerSystem._check_interruption
    _call = SamplerSystem._call
    _stamp = SamplerSystem._stamp
    _capture = SamplerSystem._capture
    _kernel_command = SamplerSystem._kernel_command
    _raw_pid = staticmethod(SamplerSystem._raw_pid)
    _native_error = staticmethod(SamplerSystem._native_error)
    evidence = SamplerSystem.evidence

    def __init__(self, *, pinned, supervisor, boot, kernel_reader, popen,
                 original_type, waitpid, selector_factory, reader, set_blocking,
                 writer, pause, now_ns, recorder, env, metadata_query,
                 census_query, retain):
        self._options = dict(pinned=deepcopy(pinned), supervisor=deepcopy(supervisor),
            boot=boot, kernel_reader=kernel_reader, popen=popen, original_type=original_type,
            waitpid=waitpid, selector_factory=selector_factory, reader=reader,
            set_blocking=set_blocking, writer=writer, pause=pause, now_ns=now_ns,
            recorder=recorder, env=dict(env), metadata_query=metadata_query,
            census_query=census_query, retain=retain)
        self.registry = self.transport = None
        self._host_binding = None

    def bind_host(self, guard, raw_now_ns, parent, boot):
        if (self._host_binding is not None or self.registry is not None
                or raw_now_ns is not self._options['now_ns']
                or parent != self._options['supervisor']['pid'] or boot != self._options['boot']):
            raise Refusal('fresh_admission_host_binding')
        self._host_binding = (guard, raw_now_ns, parent, boot)
        self._initialize(guard=guard, **self._options)
        self.binding_check(guard, raw_now_ns, parent, boot)

    def _initialize(self, *, pinned, supervisor, boot, kernel_reader, popen,
                    original_type, waitpid, selector_factory, reader, set_blocking,
                    writer, pause, now_ns, recorder, env, metadata_query,
                    census_query, retain, guard):
        self.pinned, self.supervisor = deepcopy(pinned), deepcopy(supervisor)
        self.boot, self.guard, self.now_ns = boot, guard, now_ns
        self.interruption = None
        self.blocked = self.used = False
        self.actual_originals = True
        self.acquisitions, self._raw_recorded = [], set()
        self.inputs = {}
        self.recorder = lambda event, value: self._call(guard.call, recorder,
            event.replace('sampler', 'fresh-admission'), value)
        self.ns = _NsClock(lambda: self._call(guard.call, now_ns))
        if (not callable(retain) or not callable(metadata_query)
                or not callable(census_query) or type(kernel_reader) is not str
                or not kernel_reader.startswith('/') or '\x00' in kernel_reader):
            raise Refusal('fresh_admission_configuration')
        self.kernel = tuple(kernel_argv(kernel_reader))
        self.lsof = None  # No optional lsof command is admitted.
        self._enroll()

        def call(function, *args, **kwargs):
            return self._call(guard.call, function, *args, **kwargs)

        def acquire(*args, **kwargs):
            if self.blocked:
                raise Refusal('fresh_admission_handoff_unresolved')
            entry = dict(argv=tuple(args[0]), raw=None, wrapper=None, error=None)
            self.acquisitions.append(entry)
            try:
                guard.check()
                raw = self._call(popen, *args, **kwargs)
                entry['raw'] = raw
                self._call(retain, raw)
                guard.check()
                return raw
            except BaseException as exc:
                self.blocked = True
                entry['error'] = dict(type=type(exc).__name__, reason=str(exc)[:512])
                raise

        def waiter(raw):
            entries = [entry for entry in self.acquisitions if entry['raw'] is raw]
            if len(entries) != 1 or entries[0]['wrapper'] is not None:
                raise Refusal('fresh_admission_native_wait_acquisition')
            result = NativeWait(raw, original_type=original_type,
                waitpid=lambda *args: call(waitpid, *args), now_ns=lambda: call(now_ns),
                park=lambda seconds: call(pause, seconds), recorder=self.recorder)
            entries[0]['wrapper'] = result
            return result

        class Selector:
            def __init__(self):
                self.original = call(selector_factory)

            def __getattr__(self, name):
                guard.check()
                value = getattr(self.original, name)
                return (lambda *args, **kwargs: call(value, *args, **kwargs)) if callable(value) else value

        self._io = OwnedMetadataIdentityTransport(
            dict(cwd=pinned['base'], env=dict(env), metadata_argv=(PS, self.kernel)),
            popen=acquire, selector_factory=Selector, clock=lambda: self._stamp()/1e9,
            reader=lambda *args: call(reader, *args), set_blocking=lambda *args: call(set_blocking, *args),
            writer=lambda *args: call(writer, *args), pause=lambda *args: call(pause, *args),
            journal=lambda value: self.recorder('fresh-admission-transport', deepcopy(value)),
            raw_sink=None, now_ns=now_ns, native_wait_factory=lambda raw: call(waiter, raw),
            metadata_query=lambda raw: call(metadata_query, raw),
            census_query=lambda raw: call(census_query, raw), expected_parent_pid=supervisor['pid'],
            expected_boot=boot, prereap_kind='bsdinfo-prereap')
        self._io.ns_clock = self.ns
        self.registry = self.transport = self._io
        self._catalog = deepcopy(self._io.config)
        self._callbacks = {key: getattr(self._io, key) for key in
            ('_wait_factory', '_native_reader', '_metadata_query', '_census_query')}

    def _enroll(self):
        self.expected = {name: self._row(row) for name, row in
            (('writer', self.pinned['roles']['writer']), ('supervisor', self.supervisor))}
        self.allowed_pids = frozenset(row['pid'] for row in self.expected.values())
        if (len(self.allowed_pids) != 2 or any(type(pid) is not int or not 1 < pid <= 2**31-1
                for pid in self.allowed_pids) or any(row['boot'] != self.boot or row['uid'] != 503
                or type(row['path']) is not str or not row['path'].startswith('/')
                or '\x00' in row['path'] for row in self.expected.values())):
            raise Refusal('fresh_admission_subjects')


    @staticmethod
    def _row(role):
        return dict(pid=role['pid'], ppid=role['ppid'], uid=role['uid'],
            birth=[role['start_seconds'], role['start_microseconds']],
            boot=role['boot'], path=role['executable'], alive=True)

    def _subject_scope(self):
        options = self._options
        canonical = dict(writer=self._row(options['pinned']['roles']['writer']),
                         supervisor=self._row(options['supervisor']))
        if (self.pinned != options['pinned'] or self.supervisor != options['supervisor']
                or self.expected != canonical or type(self.allowed_pids) is not frozenset
                or self.allowed_pids != frozenset(row['pid'] for row in canonical.values())
                or self.boot != options['boot'] or self.lsof is not None
                or self.kernel != tuple(kernel_argv(options['kernel_reader']))):
            raise Refusal('fresh_admission_subject_scope_changed')

    def binding_check(self, guard, raw_now_ns, parent, boot):
        if self._host_binding != (guard, raw_now_ns, parent, boot) or self.registry is None:
            raise Refusal('fresh_admission_host_unbound')
        self._subject_scope()
        io = self._io
        if (guard is not self.guard or raw_now_ns is not self.now_ns
                or self.registry is not io or self.transport is not io or type(io) is not OwnedMetadataIdentityTransport
                or parent != self.supervisor['pid'] or boot != self.boot
                or io._identity_parent != parent or io._identity_boot != boot
                or io._identity_uid != 503 or io._prereap_kind != 'bsdinfo-prereap'
                or io.config != self._catalog or io.now_ns is not raw_now_ns or io._census_binding is not io._census_query
                or any(getattr(io, key) is not value for key, value in self._callbacks.items())
                or self.used or self.blocked or self.acquisitions or io.registry
                or io.retained_originals or io.retained_waiters or io.acquisition_unknown
                or io._waiter_bindings or io._wait_unknown or io._receipts or io._bindings
                or io._read_context is not None or io.wait_uncertain or io.loss is not None
                or io.journal_failed or io.events or io.records or io.raw or io.control_sent
                or io.metadata_role is not None or io.metadata_serial != 0
                or io.record_overflow != 0 or io.sink_records != 0 or io.sink_bytes != 0
                or io.trace_sink_error is not None
                or io._identity_rows or io._acquired_argv or io._census_roles
                or io._identity_interruption is not None or io._identity_query_active):
            raise Refusal('fresh_admission_binding')
        guard.check()

    def _deadline(self, deadline_ns):
        self.guard.check()
        self._check_interruption()
        if (type(deadline_ns) is not int or not 0 < deadline_ns <= 2**63-1
                or self._stamp() >= deadline_ns):
            raise Refusal('fresh_admission_deadline')
        return deadline_ns/1e9

    def _archive_new_raw(self):
        for role in self._io.registry:
            if role not in self._raw_recorded:
                self._raw_recorded.add(role)
                self.recorder('fresh-admission-original-raw', dict(role=role,
                    input=self.inputs.get(role), phase=('writer-before', 'supervisor-before',
                        'census', 'writer-after', 'supervisor-after')[int(role.split('_')[1])-1],
                    **{name: bytes(self._io.raw.get(role+'_'+name, b''))
                        for name in ('stdout', 'stderr')}))

    def custody_settled(self):
        self._check_interruption()
        return (not self.blocked and len(self.acquisitions) == len(self._io.registry)
                and self._io.custody_settled())

    def _query(self, pid, deadline):
        role = 'metadata_'+str(self._io.metadata_serial+1)
        data = (str(pid)+'\n').encode('ascii')
        self.inputs[role] = data
        return decode(self._capture(self.kernel, deadline, data)['stdout'], pid)

    def probe(self, pinned, supervisor, deadline_ns):
        if self._host_binding is None or self.registry is None:
            raise Refusal('fresh_admission_host_unbound')
        self.binding_check(*self._host_binding)
        if self.used or pinned != self.pinned or supervisor != self.supervisor:
            raise Refusal('fresh_admission_one_shot_subjects')
        self.used = True
        try:
            writer, owner = self.expected['writer']['pid'], self.expected['supervisor']['pid']
            first = [self._query(pid, deadline_ns) for pid in (writer, owner)]
            census = parse_census(self._capture(PS, deadline_ns)['stdout'])
            last = [self._query(pid, deadline_ns) for pid in (writer, owner)]
            result = {}
            keys = ('pid', 'parent', 'uid', 'start_seconds', 'start_microseconds', 'boot')
            for name, before, after in zip(('writer', 'supervisor'), first, last):
                rows = [row for row in census if row['pid'] == before['pid']]
                if (any(before[key] != after[key] for key in keys) or len(rows) != 1
                        or rows[0]['ppid'] != before['parent'] or rows[0]['uid'] != before['uid']):
                    raise Refusal('fresh_admission_bookends')
                observed = dict(pid=before['pid'], ppid=before['parent'], uid=before['uid'],
                    birth=[before['start_seconds'], before['start_microseconds']],
                    boot=before['boot'], path=rows[0]['comm'], alive=True)
                if observed != self.expected[name]:
                    raise Refusal('fresh_admission_identity')
                result[name] = observed
            self._deadline(deadline_ns)
            if not self.custody_settled():
                raise Refusal('fresh_admission_originals_unsettled')
            self.recorder('fresh-admission-evidence', self.evidence())
            self._deadline(deadline_ns)
            return result
        except BaseException:
            self.blocked = True
            raise
