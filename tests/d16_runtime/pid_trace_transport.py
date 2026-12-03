"""Offline-injectable original-child transport; construction launches nothing."""
import json
import os
import selectors
import subprocess
import time
from collections import deque
from .pid_trace_host import Refusal
from .pid_trace_metadata import Metadata


class HostTransport(Metadata):
    def __init__(self, config, *, popen=subprocess.Popen,
                 selector_factory=selectors.DefaultSelector, clock=time.monotonic,
                 reader=os.read, set_blocking=os.set_blocking, observer=None,
                 journal=None, raw_sink=None, writer=os.write, pause=time.sleep):
        self.config = dict(config)
        self.popen, self.clock, self.reader = popen, clock, reader
        self.set_blocking, self.writer, self.pause = set_blocking, writer, pause
        self.selector = selector_factory()
        self.observer, self.sink, self.raw_sink = observer, journal, raw_sink
        self.registry, self.events, self.records = {}, deque(), deque()
        self.loss, self.journal_failed = None, False
        self.record_overflow, self.control_sent = 0, []
        self.sink_records, self.sink_bytes = 0, 0
        # At most 256 metadata originals: stdout262144/stderr4096 each.
        self.metadata_role, self.metadata_serial = None, 0
        self.raw = {}

    def journal(self, record):
        size = len(json.dumps(record, separators=(',', ':')).encode('utf-8'))
        if size > 65536:
            self.journal_failed = True
            raise Refusal('journal_record_byte_cap')
        if len(self.records) >= 256:
            self.records.popleft()
            self.record_overflow += 1
        self.records.append(record)
        if self.sink is not None:
            if self.sink_records >= 2048 or self.sink_bytes+size > 4194304:
                self.journal_failed = True
                raise Refusal('journal_record_cap')
            self.sink_records += 1
            self.sink_bytes += size
            try:
                self.sink(record)
            except BaseException:
                self.journal_failed = True
                raise

    def _start(self, role, argv, *, control=False):
        if role in self.registry:
            raise Refusal('original_role_already_started')
        child = self.popen(list(argv), stdin=subprocess.PIPE if control else subprocess.DEVNULL,
                           stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                           cwd=self.config['cwd'], env=dict(self.config['env']),
                           close_fds=True)
        # Register the original Popen before *any* fallible post-spawn action.
        record = dict(process=child, pid=child.pid, argv=tuple(argv), wait=None,
                      eof=dict(stdout=False, stderr=False),
                      eof_delivered=dict(stdout=False, stderr=False), registered=set())
        self.registry[role] = record
        self.journal(dict(event='spawn', role=role, pid=child.pid, argv=list(argv)))
        self._setup(role)
        return dict(pid=child.pid)

    def _setup(self, role):
        record = self.registry[role]
        for suffix in ('stdout', 'stderr'):
            if suffix in record['registered'] or record['eof'][suffix]:
                continue
            stream = getattr(record['process'], suffix)
            self.set_blocking(stream.fileno(), False)
            self.selector.register(stream, selectors.EVENT_READ, (role, suffix))
            record['registered'].add(suffix)
            self.raw.setdefault(role+'_'+suffix, bytearray())

    def start_helper(self):
        return self._start('helper', tuple(self.config['helper_argv']), control=True)

    def start_trace(self, argv):
        helper = self.registry.get('helper')
        if helper is None:
            raise Refusal('trace_without_original_helper')
        prefix = self.config.get('trace_prefix')
        if prefix is None:
            prefix = tuple(self.config['trace_argv'])[:-1]
        expected = (*prefix, str(helper['pid']))
        if tuple(argv) != expected:
            raise Refusal('trace_argv_not_pinned')
        return self._start('trace', tuple(argv))

    def command_helper(self, value):
        order = (b'arm\n', b'go\n', b'finish\n')
        if self.loss or self.journal_failed or len(self.control_sent) == 3 or value != order[len(self.control_sent)]:
            raise Refusal('control_disabled_or_order')
        self.control_sent.append(value)
        stream = self.registry['helper']['process'].stdin
        self.set_blocking(stream.fileno(), False)
        try:
            if self.writer(stream.fileno(), value) != len(value):
                raise Refusal('partial_control_write')
        except BaseException:
            self.loss = self.loss or 'control_write_failed'
            raise

    def close_helper_input(self):
        record = self.registry.get('helper')
        if record and record['process'].stdin is not None:
            record['process'].stdin.close()

    def _queue(self, event):
        if len(self.events) >= 64:
            self.loss = self.loss or 'event_queue_cap'
            return
        self.events.append(event)

    def _read(self, role, suffix, stream):
        name = role+'_'+suffix
        try:
            data = self.reader(stream.fileno(), 4096)
        except BlockingIOError:
            return
        if not data:
            self.registry[role]['eof'][suffix] = True
            self.selector.unregister(stream)
            stream.close()
            self.journal(dict(event='eof', role=role, stream=suffix))
            return
        cap = 4096
        if suffix == 'stdout' and (role == 'trace' or role.startswith('metadata_')):
            cap = 262144
        elif name == 'helper_stdout':
            cap = 6144
        raw = self.raw[name]
        room = max(0, cap-len(raw))
        prefix = data[:room]
        raw.extend(prefix)
        error = None
        if self.raw_sink is not None and prefix:
            try:
                self.raw_sink(name, prefix)
            except (Exception, KeyboardInterrupt) as exc:
                self.loss = self.loss or 'raw_sink_failed'
                error = exc
        if len(data) > room:
            self.loss = self.loss or 'raw_byte_cap'
        if not role.startswith('metadata_'):
            self._queue(dict(stream=name, data=data))
        if error is not None:
            raise error

    def _pump(self, deadline):
        first = None
        for role in self.registry:
            try:
                self._setup(role)
            except (Exception, KeyboardInterrupt) as exc:
                first = first or exc
        ready = self.selector.select(max(0, min(.05, deadline-self.clock())))
        seen = set()
        for key, _ in ready:
            role, suffix = key.data
            if (role, suffix) in seen:
                continue
            seen.add((role, suffix))
            try:
                self._read(role, suffix, key.fileobj)
            except (Exception, KeyboardInterrupt) as exc:
                first = first or exc
            if len(seen) >= 16:
                break
        self.waits()
        if first is not None:
            raise first

    def poll(self, deadline):
        if not self.events:
            self._pump(deadline)
        batch = [self.events.popleft() for _ in range(min(16, len(self.events)))]
        for role, record in self.registry.items():
            if role.startswith('metadata_'):
                continue
            for suffix, eof in record['eof'].items():
                name = role+'_'+suffix
                pending = any(event['stream'] == name for event in self.events)
                if eof and not pending and not record['eof_delivered'][suffix] and len(batch) < 16:
                    batch.append(dict(stream=role+'_'+suffix, eof=True))
                    record['eof_delivered'][suffix] = True
        # Delivered bytes/EOF remain available before a sticky loss is refused.
        if not batch and self.loss:
            raise Refusal(self.loss)
        return batch

    def waits(self):
        for role, record in self.registry.items():
            if record['wait'] is None:
                status = record['process'].poll()
                if status is not None:
                    record['wait'] = status
                    self.journal(dict(event='wait', role=role, status=status))
        return {role: record['wait'] for role, record in self.registry.items()}

    def custody_settled(self):
        self.waits()
        return all(record['wait'] is not None and all(record['eof'].values())
                   for record in self.registry.values()) and not self.events

    def sample(self, stage, deadline):
        if self.observer is None:
            raise Refusal('qualified_exact_identity_reader_unavailable')
        if self.metadata_role is not None:
            self._settle_metadata(deadline)
        return self.observer(self, stage, deadline)
