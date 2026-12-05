"""Opt-in injected collector originals; no providers or durable exporter."""
from copy import deepcopy
import os
import subprocess

from .held_writer_collector import CapturedTransport
from .held_writer_native_wait import NativeWait
from .pid_trace_host import Refusal


class OriginalReceiptTransport(CapturedTransport):
    """Retain native waits and exact read-zero observations independently.

    The factory must return an unused NativeWait for the supplied original.
    Receipts are detached observations, not kernel identity or lane proofs.
    """

    def __init__(self, config, *, native_wait_factory, **kwargs):
        if not callable(native_wait_factory):
            raise Refusal('collector_native_wait_factory_required')
        self._wait_factory = native_wait_factory
        self.retained_waiters = {}
        self.retained_originals = {}
        self._waiter_bindings = {}
        self._wait_unknown = set()
        self._receipts, self._bindings = {}, {}
        self.acquisition_unknown = False
        self._read_context = None
        self._trace_wait_guarded = False
        self._trace_wait_binding = None
        reader = kwargs.pop('reader')
        self._native_reader = reader
        super().__init__(config, reader=self._ingress,
                         original_waiter=self._original_wait, **kwargs)

    def _exact_trace_wait(self, callback):
        return (type(self) is OriginalReceiptTransport
                and getattr(callback, '__self__', None) is self
                and getattr(callback, '__func__', None) is OriginalReceiptTransport._original_wait
                and '_original_wait' not in vars(self))

    def _guard_trace_original_wait(self, guard):
        """Retain the exact original and its sole pre-acquisition guard wrapper."""
        from .held_writer_interruption import Interruption
        original = self.original_waiter
        if (type(guard) is not Interruption
                or getattr(guard.wrap, '__self__', None) is not guard
                or getattr(guard.wrap, '__func__', None) is not Interruption.wrap
                or 'wrap' in vars(guard) or self._trace_wait_guarded
                or self._trace_wait_binding is not None or self.registry
                or self.retained_originals or self.acquisition_unknown
                or not self._exact_trace_wait(original)):
            raise Refusal('collector_original_wait_guard_binding')
        # Mark before wrapping, so a failed wrapping attempt cannot fall back.
        self._trace_wait_guarded = True
        wrapped = guard.wrap(original)
        if not callable(wrapped) or wrapped is original:
            raise Refusal('collector_original_wait_guard_binding')
        self._trace_wait_binding = (original, wrapped, guard)
        self.original_waiter = wrapped

    def _trace_wait_callback_valid(self, expected_guard):
        callback = self.original_waiter
        if not self._trace_wait_guarded:
            return self._trace_wait_binding is None and self._exact_trace_wait(callback)
        binding = self._trace_wait_binding
        return (type(binding) is tuple and len(binding) == 3
                and self._exact_trace_wait(binding[0])
                and callback is binding[1] and binding[2] is expected_guard)

    def _adverse(self, role, reason):
        receipt = self._receipts.get(role)
        if receipt is not None and reason not in receipt['uncertainty']:
            if len(receipt['uncertainty']) < 16:
                receipt['uncertainty'].append(reason)
        self.loss = self.loss or 'collector_original_receipt_uncertain'

    def _start(self, role, argv, *, control=False):
        if (self.acquisition_unknown or role in self.registry
                or len(self.registry) >= 257
                or not (role == 'trace' or role.startswith('metadata_'))):
            raise Refusal('collector_original_acquisition_state')
        self.acquisition_unknown = True
        child = self.popen(list(argv), stdin=subprocess.PIPE if control else subprocess.DEVNULL,
                           stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                           cwd=self.config['cwd'], env=dict(self.config['env']), close_fds=True)
        self.retained_originals[role] = child
        record = dict(process=child, pid=child.pid, argv=tuple(argv), wait=None,
                      eof=dict(stdout=False, stderr=False),
                      eof_delivered=dict(stdout=False, stderr=False), registered=set())
        self.registry[role] = record
        receipt = dict(pid=child.pid, argv=list(argv), raw_wait=None, returncode=None,
                       wait_ns=None, eof=dict(stdout=False, stderr=False),
                       eof_ns={}, uncertainty=[])
        self._receipts[role] = receipt
        try:
            pipes = (child.stdin, child.stdout, child.stderr)
            fds = tuple(None if p is None else p.fileno() for p in pipes)
            self._bindings[role] = (record, child, pipes, fds)
            active = [(pipe, fd) for pipe, fd in zip(pipes, fds) if pipe is not None]
            if (pipes[1] is None or pipes[2] is None
                    or any(type(fd) is not int or fd < 0 for _, fd in active)
                    or len({id(pipe) for pipe, _ in active}) != len(active)
                    or len({fd for _, fd in active}) != len(active)):
                raise Refusal('collector_original_pipes_not_independent')
            waiter = self._wait_factory(child)
            self.retained_waiters[role] = waiter
            self._waiter_bindings[role] = waiter
            if (type(waiter) is not NativeWait or waiter.original is not child
                    or waiter.pid != child.pid or waiter.raw_result is not None
                    or waiter.returncode is not None or waiter._refusal is not None
                    or waiter._busy or child.returncode is not None
                    or any(a is not b for a, b in zip(
                        (waiter.stdin, waiter.stdout, waiter.stderr), pipes))):
                raise Refusal('collector_native_wait_not_unused_original')
            self._check(role)
        except BaseException:
            self._adverse(role, 'acquisition_or_waiter_unknown')
            raise
        self.acquisition_unknown = False
        self.journal(dict(event='spawn', role=role, pid=child.pid, argv=list(argv)))
        self._setup(role)
        return dict(pid=child.pid)

    def _check(self, role, *, reading=None):
        row, child, pipes, fds = self._bindings[role]
        waiter = self.retained_waiters.get(role)
        if (self.registry.get(role) is not row or row['process'] is not child
                or self.retained_originals.get(role) is not child
                or type(child.pid) is not int or row['pid'] != child.pid
                or waiter is None or type(waiter) is not NativeWait
                or waiter is not self._waiter_bindings[role]
                or waiter.original is not child or waiter.pid != row['pid']
                or any(a is not b for a, b in zip(
                    (child.stdin, child.stdout, child.stderr), pipes))
                or any(a is not b for a, b in zip(
                    (waiter.stdin, waiter.stdout, waiter.stderr), pipes))):
            raise Refusal('collector_original_binding_changed')
        for index, suffix in ((1, 'stdout'), (2, 'stderr')):
            if not row['eof'][suffix] and pipes[index].fileno() != fds[index]:
                raise Refusal('collector_original_pipe_changed')
        if reading is not None:
            suffix, stream, fd = reading
            index = 1 if suffix == 'stdout' else 2
            if stream is not pipes[index] or fd != fds[index] or stream.fileno() != fd:
                raise Refusal('collector_original_pipe_changed')
        return waiter

    def _original_wait(self, child):
        roles = [role for role, binding in self._bindings.items() if binding[1] is child]
        if len(roles) != 1:
            raise Refusal('collector_original_wait_owner')
        role = roles[0]
        receipt = self._receipts[role]
        waiter = self.retained_waiters[role]
        try:
            if (receipt['raw_wait'] is not None or role in self._wait_unknown
                    or role in self.wait_uncertain):
                raise Refusal('collector_original_wait_repeated_or_uncertain')
            self._check(role)
            if (waiter.returncode is not None or child.returncode is not None
                    or waiter.raw_result not in (None, (0, 0))):
                raise Refusal('collector_original_wait_already_owned')
            try:
                status = waiter.poll()
            finally:
                # Retain raw native evidence even when poll's recorder refuses.
                raw = waiter.raw_result
                if (type(raw) is tuple and len(raw) == 2 and raw[0] == receipt['pid']
                        and all(type(v) is int for v in raw)):
                    receipt['raw_wait'] = raw
                    receipt['returncode'] = waiter.returncode
            self._check(role)
            if status is None:
                if waiter.raw_result != (0, 0):
                    raise Refusal('collector_original_wait_pending')
                return None
            raw = receipt['raw_wait']
            if (raw is None or type(status) is not int or status != waiter.returncode
                    or os.waitstatus_to_exitcode(raw[1]) != status
                    or child.returncode != status):
                raise Refusal('collector_original_wait_disagreement')
            receipt['wait_ns'] = self.ns_clock.stamp()
            return status
        except BaseException:
            self._wait_unknown.add(role)
            self._adverse(role, 'native_wait_or_timing_unknown')
            raise

    def _ingress(self, fd, count):
        role, suffix, stream = self._read_context
        self._check(role, reading=(suffix, stream, fd))
        try:
            data = self._native_reader(fd, count)
        except BlockingIOError:
            self._check(role, reading=(suffix, stream, fd))
            raise
        if type(data) is not bytes or len(data) > count:
            raise Refusal('collector_native_read_type_or_bound')
        receipt = self._receipts[role]
        if data == b'':
            receipt['eof'][suffix] = True
        self._check(role, reading=(suffix, stream, fd))
        if data == b'':
            receipt['eof_ns'][suffix] = self.ns_clock.stamp()
        return data

    def _read(self, role, suffix, stream):
        if (self._read_context is not None or suffix not in ('stdout', 'stderr')
                or role not in self._receipts or self._receipts[role]['eof'][suffix]):
            self._adverse(role, 'read_repeated_or_unknown')
            raise Refusal('collector_original_read_state')
        self._read_context = role, suffix, stream
        try:
            return super()._read(role, suffix, stream)
        except BlockingIOError:
            raise
        except BaseException:
            self._adverse(role, 'read_or_timing_unknown')
            raise
        finally:
            self._read_context = None

    def receipts(self):
        """Return bounded detached evidence; raw buffers remain in registry."""
        return deepcopy(dict(acquisition_unknown=self.acquisition_unknown,
                             roles=self._receipts, loss=self.loss,
                             wait_uncertain=self.wait_uncertain))
