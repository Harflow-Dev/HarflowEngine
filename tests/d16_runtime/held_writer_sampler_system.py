"""Injected private sampler metadata binding; importing performs no effects."""
from copy import deepcopy
import hashlib
import re
import struct

from .held_writer_collector import CapturedTransport, _NsClock
from .held_writer_native_wait import NativeWait
from .held_writer_sampler import ROLE_RAW_CAP
from .pid_trace_host import Refusal
from .pid_trace_kernel import argv as kernel_argv, decode
from .pid_trace_observer import PS
from .pid_trace_observations import parse_census


class SamplerSystem:
    """Bind only positively admitted private sampler originals and exact commands.

    Every system operation is injected. ``acquisitions`` retains raw originals
    even when constructing their strict wait facade fails.
    """
    def __init__(self, *, pinned, boot, kernel_reader, popen, original_type,
                 waitpid, selector_factory, reader, set_blocking, writer, pause,
                 now_ns, getpgid, getsid, recorder, env, metadata_factory=None,
                 expected_parent_pid=None, retain=None):
        self.actual_originals = metadata_factory is not None
        if not self.actual_originals and (retain is not None or expected_parent_pid is not None):
            raise Refusal('sampler_incomplete_original_binding')
        if self.actual_originals and (not callable(metadata_factory) or not callable(retain)):
            raise Refusal('sampler_original_factory_and_retention_required')
        self.pinned = deepcopy(pinned)
        self.boot = boot
        self.interruption = None
        self.recorder = lambda *args: self._call(recorder, *args)
        guarded_now_ns = lambda: self._call(now_ns)
        self.ns = _NsClock(guarded_now_ns)
        self.now_ns = now_ns
        self.getpgid = lambda pid: self._call(getpgid, pid)
        self.getsid = lambda pid: self._call(getsid, pid)
        self.acquisitions = []
        self.operations = []
        self.requests = []
        self.native_records = []
        self._operation = None
        self.blocked = False
        self._raw_recorded = set()
        roles = self.pinned.get('roles', {})
        if set(roles) != {'owner', 'writer', 'fake'}:
            raise Refusal('sampler_system_admission')
        for row in roles.values():
            if (type(row.get('pid')) is not int or not 1 < row['pid'] <= 2**31-1
                    or row.get('boot') != boot or row.get('uid') != 503
                    or not isinstance(row.get('executable'), str)
                    or not row['executable'].startswith('/')):
                raise Refusal('sampler_system_role_pin')
        if len({r['pid'] for r in roles.values()}) != 3:
            raise Refusal('sampler_system_duplicate_pid')
        binding = self.pinned.get('binding', {})
        base = self.pinned.get('base')
        if (not isinstance(base, str) or not base.startswith('/') or '\x00' in base
                or self.pinned.get('state_root') != base+'/state'
                or any(not isinstance(binding.get(k), str)
                       or re.fullmatch('[A-Za-z0-9_-]{1,64}', binding[k]) is None
                       for k in ('generation', 'task', 'attempt'))):
            raise Refusal('sampler_system_layout_pin')
        if not isinstance(kernel_reader, str) or not kernel_reader.startswith('/') or '\x00' in kernel_reader:
            raise Refusal('sampler_system_kernel_pin')
        self.kernel = tuple(kernel_argv(kernel_reader))
        self.output = (base+'/state/private-payload/'+binding['generation']+'/'+binding['task']
                       +'/'+binding['attempt']+'/stdout.raw')
        self.lsof = ('/usr/sbin/lsof', '-a', '-p', str(roles['writer']['pid']),
                     '-F0pfaDin', '-nP', '--', self.output)
        self.allowed_pids = {1, *(r['pid'] for r in roles.values())}

        def acquire(*args, **kwargs):
            if self.blocked:
                raise Refusal('sampler_raw_handoff_unresolved')
            entry = dict(argv=tuple(args[0]), raw=None, wrapper=None, error=None)
            self.acquisitions.append(entry)
            try:
                raw = self._call(popen, *args, **kwargs)
                # Save ownership before inspecting any raw property or pipe.
                entry['raw'] = raw
                if retain is not None:
                    self._call(retain, raw)
                if self.actual_originals:
                    return raw
                wrapper = NativeWait(raw, original_type=original_type, waitpid=lambda *args: self._call(waitpid, *args),
                    now_ns=guarded_now_ns, park=lambda seconds: self._call(pause, seconds),
                    recorder=self.recorder)
                entry['wrapper'] = wrapper
                return wrapper
            except BaseException as exc:
                self.blocked = True
                entry['error'] = dict(type=type(exc).__name__, reason=str(exc)[:512])
                raise

        outer = self

        class Selector:
            def __init__(self):
                self.original = outer._call(selector_factory)

            def __getattr__(self, name):
                outer._check_interruption()
                value = getattr(self.original, name)
                if callable(value):
                    return lambda *args, **kwargs: outer._call(value, *args, **kwargs)
                return value

        transport = CapturedTransport
        options = dict(original_waiter=lambda process: self._call(process.poll))
        if self.actual_originals:
            from .held_writer_owned_metadata_identity import OwnedMetadataIdentityTransport
            transport = OwnedMetadataIdentityTransport
            metadata_query, census_query = self._call(metadata_factory, boot, expected_parent_pid)
            if not callable(metadata_query) or not callable(census_query):
                raise Refusal('sampler_original_metadata_callbacks')
            def native_wait_factory(raw):
                entries = [entry for entry in self.acquisitions if entry['raw'] is raw]
                if len(entries) != 1 or entries[0]['wrapper'] is not None:
                    raise Refusal('sampler_native_wait_acquisition')
                try:
                    wrapper = NativeWait(raw, original_type=original_type,
                        waitpid=lambda *args: self._call(waitpid, *args), now_ns=guarded_now_ns,
                        park=lambda seconds: self._call(pause, seconds), recorder=self.recorder)
                    entries[0]['wrapper'] = wrapper
                    return wrapper
                except BaseException as exc:
                    self.blocked = True
                    entries[0]['error'] = dict(type=type(exc).__name__, reason=str(exc)[:512])
                    raise
            options = dict(native_wait_factory=lambda raw: self._call(native_wait_factory, raw),
                metadata_query=lambda raw: self._call(metadata_query, raw),
                census_query=lambda raw: self._call(census_query, raw),
                expected_parent_pid=expected_parent_pid, expected_boot=boot,
                prereap_kind='bsdinfo-prereap')
        self._io = transport(dict(cwd=base, env=dict(env), metadata_argv=(PS, self.lsof)), popen=acquire,
            selector_factory=Selector, clock=lambda: self._stamp()/1e9,
            reader=lambda *args: self._call(reader, *args),
            set_blocking=lambda *args: self._call(set_blocking, *args),
            writer=lambda *args: self._call(writer, *args),
            pause=lambda *args: self._call(pause, *args),
            journal=lambda record: self.recorder('sampler-transport', deepcopy(record)),
            raw_sink=None, now_ns=guarded_now_ns, **options)
        self._io.ns_clock = self.ns

    def _check_interruption(self):
        if self.interruption is not None:
            raise self.interruption

    def _call(self, function, *args, **kwargs):
        self._check_interruption()
        try:
            return function(*args, **kwargs)
        except BaseException as exc:
            if not isinstance(exc, Exception):
                self.interruption = exc
                self.blocked = True
            raise

    def _stamp(self):
        self._check_interruption()
        try:
            return self.ns.stamp()
        finally:
            self._check_interruption()

    def _deadline(self, deadline_ns):
        self._check_interruption()
        if type(deadline_ns) is not int or deadline_ns < self._stamp():
            raise Refusal('sampler_system_deadline')
        return deadline_ns/1e9

    def _begin_operation(self, kind, **scope):
        # Association is retained before any guarded request or native observation.
        if self._operation is not None:
            raise Refusal('sampler_system_nested_operation')
        operation = dict(ordinal=len(self.operations)+1, kind=kind,
                         status='pending', **scope)
        self.operations.append(operation)
        self._operation = operation
        return operation

    def _end_operation(self, operation, complete):
        operation['status'] = 'complete' if complete else 'uncertain'
        self._operation = None

    def _capture(self, argv, deadline_ns, input_data=None, *, stage=None):
        self._check_interruption()
        argv = tuple(argv)
        if argv == self.kernel:
            if (type(input_data) is not bytes
                    or not 2 <= len(input_data) <= 11
                    or re.fullmatch(rb'[1-9][0-9]{0,9}\n', input_data) is None
                    or int(input_data[:-1]) > 2**31-1
                    or int(input_data[:-1]) not in self.allowed_pids):
                raise Refusal('sampler_system_kernel_pid')
        elif argv not in (PS, self.lsof) or input_data is not None:
            raise Refusal('sampler_system_command')
        if self.blocked or self._io.wait_uncertain:
            raise Refusal('sampler_system_unresolved')
        serial = self._io.metadata_serial
        request = None
        if stage is not None:
            request = dict(serial=None, role=None,
                operation=None if self._operation is None else self._operation['ordinal'],
                stage=stage, argv=argv, input_data=input_data, status='pending')
            self.requests.append(request)
        try:
            if argv == self.kernel:
                self._kernel_command(argv, deadline_ns, input_data)
            else:
                self._io.metadata(argv, self._deadline(deadline_ns))
            if request is not None and self._io.metadata_serial != serial+1:
                raise Refusal('sampler_system_request_association')
            role = 'metadata_'+str(serial+1)
            record = self._io.registry[role]
            result = dict(stdout=bytes(self._io.raw.get(role+'_stdout', b'')),
                stderr=bytes(self._io.raw.get(role+'_stderr', b'')),
                wait_status=record['wait'], stdout_eof=record['eof']['stdout'],
                stderr_eof=record['eof']['stderr'])
            if (record['argv'] != argv or result['wait_status'] != 0
                    or not result['stdout_eof'] or not result['stderr_eof']
                    or result['stderr'] or self._io.loss or self._io.journal_failed):
                raise Refusal('sampler_system_capture')
            if self.actual_originals:
                receipt = self._io.receipts()['roles'][role]
                identity = receipt.get('census_identity', receipt.get('metadata_identity'))
                if (receipt['raw_wait'] != (record['pid'], 0)
                        or not all(receipt['eof'].values()) or receipt['uncertainty']
                        or not identity or identity['identity'] is None
                        or identity['refusal'] is not None):
                    self.blocked = True
                    raise Refusal('sampler_system_original_receipt')
            self._deadline(deadline_ns)
            self.recorder('sampler-command', dict(role=role, wait_status=result['wait_status'],
                stdout_eof=result['stdout_eof'], stderr_eof=result['stderr_eof']))
            self._deadline(deadline_ns)
        except BaseException as exc:
            if not isinstance(exc, Exception):
                self.interruption = exc
                self.blocked = True
            raise
        finally:
            if request is not None:
                actual_serial = self._io.metadata_serial
                if actual_serial == serial:
                    request['status'] = 'not_started'
                elif actual_serial == serial+1:
                    request.update(serial=actual_serial, role='metadata_'+str(actual_serial),
                                   status='uncertain')
                else:
                    self.blocked = True
                    request['status'] = 'uncertain'
                    raise Refusal('sampler_system_request_association')
            self._check_interruption()
            # Input/write/setup uncertainty cannot silently authorize replacement.
            if (self._io.wait_uncertain or self._io.loss or self._io.journal_failed
                    or self._io.metadata_role is not None):
                self.blocked = True
            self._archive_new_raw()
            self.recorder('sampler-system-evidence', self.evidence())
        self._deadline(deadline_ns)
        if request is not None:
            request['status'] = 'complete'
        return result

    def _kernel_command(self, argv, deadline_ns, input_data):
        """Write kernel stdin once; uncertain input never closes or replaces it.

        The inherited Metadata input finally closes even after interruption. This
        kernel-only branch retains the same serial original and capture machinery
        but closes stdin only after a successful exact write.
        """
        io = self._io
        deadline = self._deadline(deadline_ns)
        if argv != self.kernel:
            raise Refusal('sampler_system_kernel_command')
        if io.metadata_role is not None:
            io._settle_metadata(deadline)
            raise Refusal('previous_metadata_command_settled')
        if io.clock() >= deadline:
            raise Refusal('metadata_deadline')
        if io.metadata_serial >= 256:
            raise Refusal('metadata_command_cap')
        io.metadata_serial += 1
        role = 'metadata_'+str(io.metadata_serial)
        io.metadata_role = role
        # No input-error cleanup: the exact original and its open stdin remain
        # inspectable, and _capture permanently blocks further acquisition.
        io._start(role, argv, control=True)
        stream = io.registry[role]['process'].stdin
        io.set_blocking(self._call(stream.fileno), False)
        written = io.writer(self._call(stream.fileno), input_data)
        if type(written) is not int or written != len(input_data):
            raise Refusal('metadata_partial_input')
        self._call(stream.close)
        record = io._settle_metadata(deadline)
        if record['wait'] != 0 or io.loss or io.journal_failed:
            raise Refusal('metadata_status_or_capture')
        if io.raw[role+'_stderr']:
            raise Refusal('metadata_stderr')

    def metadata(self, argv, deadline_ns):
        if tuple(argv) != self.lsof:
            raise Refusal('sampler_system_lsof_only')
        operation = self._begin_operation('metadata')
        complete = False
        try:
            result = self._capture(argv, deadline_ns, stage='lsof')
            complete = True
            return result
        finally:
            self._end_operation(operation, complete)

    def _kernel(self, pid, deadline_ns, *, stage=None):
        raw = self._capture(self.kernel, deadline_ns, (str(pid)+'\n').encode('ascii'),
                            stage=stage)['stdout']
        row = decode(raw, pid)
        if row['boot'] != self.boot:
            raise Refusal('sampler_system_boot')
        return row, raw

    def boot_probe(self, deadline_ns):
        operation = self._begin_operation('boot_probe', pid=1)
        complete = False
        try:
            row, raw = self._kernel(1, deadline_ns, stage='boot')
            self.recorder('sampler-boot', dict(record=row, raw=raw))
            self._deadline(deadline_ns)
            complete = True
            return row
        finally:
            self._end_operation(operation, complete)

    def _native(self, pid, deadline_ns, *, stage=None):
        self._deadline(deadline_ns)
        group, session = self.getpgid(pid), self.getsid(pid)
        if any(type(value) is not int or not 0 < value <= 2**31-1 for value in (group, session)):
            raise Refusal('sampler_system_native_shape')
        receipt = dict(pid=pid, pgid=group, session=session, observed_ns=self._stamp())
        self.native_records.append(dict(operation=None if self._operation is None
            else self._operation['ordinal'], stage=stage, **deepcopy(receipt)))
        self.recorder('sampler-native', deepcopy(receipt))
        self._deadline(deadline_ns)
        return group, session

    def role_probe(self, name, pid, deadline_ns):
        pin = self.pinned['roles'].get(name)
        if pin is None or type(pid) is not int or pid != pin['pid']:
            raise Refusal('sampler_system_role_scope')
        operation = self._begin_operation('role_probe', name=name, pid=pid)
        complete = False
        try:
            first, raw_first = self._kernel(pid, deadline_ns, stage='kernel_before')
            native_before = self._native(pid, deadline_ns, stage='native_before')
            raw_ps = self._capture(PS, deadline_ns, stage='ps')['stdout']
            native_after = self._native(pid, deadline_ns, stage='native_after')
            last, raw_last = self._kernel(pid, deadline_ns, stage='kernel_after')
            rows = [r for r in parse_census(raw_ps) if r['pid'] == pid]
            keys = ('pid', 'parent', 'uid', 'start_seconds', 'start_microseconds', 'boot')
            if (any(first[k] != last[k] for k in keys) or native_before != native_after
                    or len(rows) != 1 or rows[0]['ppid'] != first['parent']
                    or rows[0]['uid'] != first['uid'] or rows[0]['comm'] != pin['executable']):
                raise Refusal('sampler_system_role_changed')
            role = dict(pid=first['pid'], ppid=first['parent'], uid=first['uid'],
                pgid=native_before[0], session=native_before[1], boot=first['boot'],
                start_seconds=first['start_seconds'], start_microseconds=first['start_microseconds'],
                executable=rows[0]['comm'])
            if role != pin:
                raise Refusal('sampler_system_role_identity')
            chunks = (raw_first, raw_ps, raw_last)
            raw = b''.join(struct.pack('>I', len(chunk)) for chunk in chunks)+b''.join(chunks)
            if len(raw) > ROLE_RAW_CAP:
                raise Refusal('sampler_system_role_raw_cap')
            self._deadline(deadline_ns)
            complete = True
            return dict(role=role, alive=True, zombie=False, raw=raw)
        finally:
            self._end_operation(operation, complete)

    def custody_settled(self):
        self._check_interruption()
        return (not self.blocked and len(self.acquisitions) == len(self._io.registry)
                and self._io.custody_settled())

    def _archive_new_raw(self):
        # Each original's retained raw streams are emitted once, after this
        # command settles or refuses. Later diagnostics carry only integrity IDs.
        for role in self._io.registry:
            if role in self._raw_recorded:
                continue
            raw = {suffix: bytes(self._io.raw.get(role+'_'+suffix, b''))
                   for suffix in ('stdout', 'stderr')}
            self._raw_recorded.add(role)
            self.recorder('sampler-original-raw', dict(role=role, **raw))

    def retained_transcript(self):
        """Detach exact retained inputs and associations for the selected producer.

        This explicit export is never included in per-command recorder output.
        Bounds follow the existing 256-command transport limit: each public
        operation consumes at least one command in an admitted transcript, and
        a role probe contributes at most two native observations. Repeated failed
        calls may exceed these limits; export then refuses without truncation.
        Complete requests passed capture, recorder and final deadline checks.
        Not-started requests retain null serial/role; uncertain input is never
        proof of a successful write. Historical boot probes remain explicit so active
        replay can refuse them. No query, clock or transport operation is added.
        """
        if (len(self.operations) > 256 or len(self.requests) > 256
                or len(self.native_records) > 512):
            raise Refusal('sampler_system_transcript_cap')
        return dict(operations=deepcopy(self.operations), requests=deepcopy(self.requests),
            native_records=deepcopy(self.native_records),
            raw_streams={key: bytes(value) for key, value in self._io.raw.items()})

    def evidence(self):
        records = {}
        for role, row in self._io.registry.items():
            records[role] = {key: deepcopy(row.get(key)) for key in
                ('pid', 'argv', 'wait', 'wait_ns', 'eof', 'eof_ns')}
        raw = {key: bytes(value) for key, value in self._io.raw.items()}
        result = dict(blocked=self.blocked, records=records, raw_ids=sorted(self._raw_recorded),
            lengths={key: len(value) for key, value in raw.items()},
            sha256={key: hashlib.sha256(value).hexdigest() for key, value in raw.items()},
            wait_uncertain=deepcopy(self._io.wait_uncertain), loss=self._io.loss,
            acquisitions=[dict(argv=e['argv'], acquired=e['raw'] is not None,
                wrapped=e['wrapper'] is not None, error=deepcopy(e['error']),
                native_raw=None if e['wrapper'] is None else e['wrapper'].raw_result,
                native_status=None if e['wrapper'] is None else e['wrapper'].returncode,
                raw_pid=self._raw_pid(e), native_error=self._native_error(e),
                native_refusal=None if e['wrapper'] is None or e['wrapper']._refusal is None
                    else str(e['wrapper']._refusal)[:512],
                refusal_recorder_error=None if e['wrapper'] is None else e['wrapper'].refusal_recorder_error)
                for e in self.acquisitions])
        if self.actual_originals:
            result.update(originals=self._io.receipts(), interrupted=self.interruption is not None)
        return result

    @staticmethod
    def _raw_pid(entry):
        # Do not invoke a potentially effectful property on a failed handoff.
        raw = entry['raw']
        try:
            fields = object.__getattribute__(raw, '__dict__') if raw is not None else {}
        except (AttributeError, TypeError):
            fields = {}
        pid = fields.get('pid') if type(fields) is dict else None
        return pid if type(pid) is int and 0 < pid <= 2**31-1 else None

    @staticmethod
    def _native_error(entry):
        wrapper = entry['wrapper']
        if wrapper is None:
            return None
        error = getattr(wrapper, 'native_error', None)
        if not isinstance(error, dict):
            return None
        number = error.get('errno')
        return dict(type=str(error.get('type'))[:128],
                    errno=number if type(number) is int else None)
