"""Captured collector structural transcript; no settlement or lane authority.

This stage authenticates fixed request/custody relations and raw parser inputs.
It does not replay the complete binding algorithm or grant a healthy row proof.
Only the later reviewed cross-role reducer may derive release-facing results.
"""
from copy import deepcopy
from dataclasses import dataclass
import json
import os
import re

from .held_writer_collector import Collector, PREFIX
from .held_writer_native_wait import NativeWait
from .held_writer_collector_original_receipts import OriginalReceiptTransport
from .held_writer_owned_metadata_identity import OwnedMetadataIdentityTransport
from .held_writer_committed_collector import Binding, _binding
from .pid_trace_kernel import argv as kernel_argv, decode as decode_kernel
from .pid_trace_observer import PS
from .pid_trace_observations import parse_census
from .pid_trace_host import Refusal, tracer_chain
from .policy import CustodyError

CAP = 16 * 1024 * 1024


def require(value, reason):
    if not value:
        raise CustodyError('collector_capture:' + reason)


@dataclass(frozen=True)
class Pins:
    binding: Binding
    kernel_reader: str
    writer_pid: int
    supervisor_pid: int
    settlement_deadline_ns: int


@dataclass(frozen=True)
class Metadata:
    serial: int
    original_pid: int
    request: bytes | None
    stdout: bytes
    kernel_record: tuple | None


@dataclass(frozen=True)
class Transcript:
    """Immutable checked structural evidence, deliberately not a Result."""
    raw: bytes
    original_pid: int
    raw_status: int  # Terminal only; nonzero is not healthy or release authority.
    stdout: bytes
    stderr: bytes  # Retained verbatim; structural acceptance does not admit it as healthy.
    metadata: tuple
    chain: tuple
    final_census: tuple


def _keys(value, keys):
    require(type(value) is dict and set(value) == set(keys.split()), 'exact_fields')


def _integer(value, minimum=1, maximum=2**63-1):
    require(type(value) is int and minimum <= value <= maximum, 'integer')
    return value


def _pins(pins):
    require(type(pins) is Pins, 'exact_pins')
    binding = _binding(pins.binding)
    _integer(pins.writer_pid, maximum=2**31-1)
    _integer(pins.supervisor_pid, maximum=2**31-1)
    _integer(pins.settlement_deadline_ns)
    require(pins.writer_pid != pins.supervisor_pid, 'distinct_roles')
    require(type(pins.kernel_reader) is str and pins.kernel_reader.startswith('/')
            and all(p not in ('', '.', '..') for p in pins.kernel_reader[1:].split('/'))
            and '\x00' not in pins.kernel_reader, 'kernel_path')
    return binding


def _hex(value, cap):
    require(type(value) is str and len(value) % 2 == 0 and len(value) <= 2*cap
            and re.fullmatch('[0-9a-f]*', value) is not None, 'bounded_hex')
    return bytes.fromhex(value)


def _encode(value):
    raw = json.dumps(value, sort_keys=True, separators=(',', ':'),
                     ensure_ascii=True, allow_nan=False).encode('ascii')
    require(0 < len(raw) <= CAP, 'file_cap')
    return raw


def _pairs(items):
    value = {}
    for key, item in items:
        require(key not in value, 'duplicate_key')
        value[key] = item
    return value


def _registry(record):
    return {k: deepcopy(record[k]) for k in ('pid', 'argv', 'wait', 'wait_ns', 'eof', 'eof_ns')}


def _original(transport, role):
    row = transport._receipts[role]
    return {k: deepcopy(row[k]) for k in
            ('pid', 'argv', 'raw_wait', 'returncode', 'wait_ns', 'eof', 'eof_ns', 'uncertainty')}


def _stream(transport, role):
    return dict(stdout=bytes(transport.raw[role+'_stdout']).hex(),
                stderr=bytes(transport.raw[role+'_stderr']).hex())


def _source(transport, roles):
    require(not transport.acquisition_unknown and not transport.wait_uncertain
            and not transport.loss and not transport.journal_failed
            and not transport._wait_unknown and transport._read_context is None
            and set(transport.registry) == set(roles)
            and set(transport._receipts) == set(roles)
            and set(transport.retained_originals) == set(roles)
            and set(transport.retained_waiters) == set(roles), 'source_original_roster')
    require(set(transport.raw) == {r+'_'+s for r in roles for s in ('stdout', 'stderr')},
            'source_stream_roster')
    for role in roles:
        record, child = transport.registry[role], transport.retained_originals[role]
        waiter = transport.retained_waiters[role]
        require(type(waiter) is NativeWait, 'source_exact_waiter')
        binding = transport._bindings[role]
        pipes = binding[2]
        require(type(pipes) is tuple and len(pipes) == 3
                and all(actual is saved for actual, saved in zip(
                    (child.stdin, child.stdout, child.stderr), pipes))
                and all(actual is saved for actual, saved in zip(
                    (waiter.stdin, waiter.stdout, waiter.stderr), pipes)),
                'source_original_stream_binding')
        require(type(waiter) is NativeWait and waiter._refusal is None
                and record['process'] is child and waiter.original is child
                and transport._bindings[role][0] is record
                and transport._bindings[role][1] is child
                and transport._waiter_bindings[role] is waiter
                and record['pid'] == child.pid == waiter.pid
                and waiter.raw_result == tuple(transport._receipts[role]['raw_wait'])
                and waiter.returncode == record['wait'], 'source_original_binding')


def produce(collector, *, pins):
    """Capture authentic retained originals; no Result or callback is accepted."""
    binding = _pins(pins)
    require(type(collector) is Collector and collector.original_bindings is not None
            and type(collector.trace) is OriginalReceiptTransport
            and type(collector.meta) is OwnedMetadataIdentityTransport
            and collector.bound is True and collector.settled is True
            and collector.input_uncertain is False, 'source_bound_collector')
    c, trace, meta = collector, collector.trace, collector.meta
    Collector.validate_original_bindings(trace, meta, c.original_bindings, trace.now_ns)
    require(trace.now_ns is meta.now_ns and meta.metadata_role is None
            and meta._identity_interruption is None and not meta._identity_query_active,
            'source_metadata_settled')
    roles = ['metadata_'+str(n) for n in range(1, meta.metadata_serial+1)]
    require(0 < len(roles) <= 256, 'metadata_count')
    _source(trace, ['trace'])
    _source(meta, roles)
    require(set(meta._identity_rows) == set(roles), 'source_identity_roster')
    inputs = set()
    rows = []
    for serial, role in enumerate(roles, 1):
        argv = tuple(meta.registry[role]['argv'])
        request = None
        if argv == tuple(kernel_argv(pins.kernel_reader)):
            inputs.add(serial)
            require(serial in c.metadata_inputs, 'source_missing_input')
            request = c.metadata_inputs[serial].hex()
        rows.append(dict(serial=serial, registry=_registry(meta.registry[role]),
            original=_original(meta, role), streams=_stream(meta, role), request=request,
            identity=deepcopy(meta._identity_rows[role])))
    require(set(c.metadata_inputs) == inputs, 'source_input_roster')
    document = dict(schema='d16-held-collector-evidence-v1', variant='captured',
        binding=binding, ready_ns=c.ready_ns, start_ns=c.start_ns,
        start_post_ns=c.start_post_ns, root=dict(registry=_registry(trace.registry['trace']),
        original=_original(trace, 'trace'), streams=_stream(trace, 'trace')),
        metadata=rows, chain=deepcopy(c.chain), candidates=deepcopy(c.candidates),
        final_census=deepcopy(c.final_census))
    raw = _encode(document)
    decode_structural(raw, pins=pins)
    return raw


def _custody(row, original, argv, start, end):
    _keys(row, 'pid argv wait wait_ns eof eof_ns')
    _keys(original, 'pid argv raw_wait returncode wait_ns eof eof_ns uncertainty')
    pid = _integer(row['pid'], maximum=2**31-1)
    require(type(row['argv']) is list and row['argv'] == list(argv)
            and original['argv'] == row['argv'] and original['pid'] == pid,
            'original_argv_pid')
    raw = original['raw_wait']
    require(type(raw) is list and len(raw) == 2 and type(raw[0]) is int
            and raw[0] == pid, 'raw_wait_pid')
    status = _integer(raw[1], 0, 65535)
    require((status & 255 == 0 and os.WIFEXITED(status))
            or (status & 65280 == 0 and os.WIFSIGNALED(status)), 'terminal_wait')
    require(type(row['wait']) is int and type(original['returncode']) is int
            and row['wait'] == original['returncode'] == os.waitstatus_to_exitcode(status)
            and original['uncertainty'] == [], 'original_status')
    require(start <= _integer(original['wait_ns']) <= _integer(row['wait_ns']) < end,
            'original_wait_time')
    for evidence in (row, original):
        require(type(evidence['eof']) is dict and evidence['eof'] ==
                {'stdout': True, 'stderr': True}
                and all(type(v) is bool for v in evidence['eof'].values()), 'dual_read_zero')
        _keys(evidence['eof_ns'], 'stdout stderr')
    for suffix in ('stdout', 'stderr'):
        require(start <= _integer(original['eof_ns'][suffix])
                <= _integer(row['eof_ns'][suffix]) < end, 'original_eof_time')
    return pid, status


def _identity(value, pid, pins, census):
    _keys(value, 'query_attempted observation identity refusal')
    require(value['query_attempted'] is True and value['refusal'] is None
            and value['observation'] == value['identity'], 'original_identity_observation')
    row = value['identity']
    common = 'pid parent_pid boot birth_sec birth_usec kind status'
    _keys(row, common + (' real_uid effective_uid' if census else ' uid'))
    require(type(row['pid']) is int and row['pid'] == pid
            and type(row['parent_pid']) is int and row['parent_pid'] == pins.supervisor_pid
            and row['boot'] == pins.binding.boot, 'metadata_original_identity')
    _integer(row['birth_sec'])
    _integer(row['birth_usec'], 0, 999999)
    uid_fields = (('real_uid', 503), ('effective_uid', 0)) if census else (('uid', 503),)
    require(all(type(row[k]) is int and row[k] == expected for k, expected in uid_fields),
            'metadata_original_uid')
    require(type(row['status']) is int and ((row['kind'] == 'live'
            and row['status'] in ((2, 3) if census else (1, 2, 3, 4)))
            or (row['kind'] == ('census-prereap' if census else 'bsdinfo-prereap')
                and row['status'] == 5)), 'metadata_original_kind')


def decode_structural(raw, *, pins):
    """Parse captured data without asserting bind replay or release eligibility."""
    binding = _pins(pins)
    require(type(raw) is bytes and 0 < len(raw) <= CAP, 'file_cap')
    try:
        d = json.loads(raw.decode('ascii'), object_pairs_hook=_pairs,
            parse_constant=lambda v: (_ for _ in ()).throw(CustodyError('collector_capture:constant')))
    except (UnicodeError, ValueError, TypeError, RecursionError) as exc:
        raise CustodyError('collector_capture:encoding') from exc
    _keys(d, 'schema variant binding ready_ns start_ns start_post_ns root metadata chain candidates final_census')
    require(d['schema'] == 'd16-held-collector-evidence-v1' and d['variant'] == 'captured'
            and d['binding'] == binding and _encode(d) == raw, 'canonical_binding')
    ready, start, post = (_integer(d[k]) for k in ('ready_ns', 'start_ns', 'start_post_ns'))
    require(ready <= start <= post < ready+30_000_000_000, 'collector_start_time')
    require(pins.settlement_deadline_ns > ready, 'independent_settlement_deadline')
    end = pins.settlement_deadline_ns
    _keys(d['root'], 'registry original streams')
    pid, status = _custody(d['root']['registry'], d['root']['original'],
                          (*PREFIX, str(pins.writer_pid)), start, end)
    _keys(d['root']['streams'], 'stdout stderr')
    stdout = _hex(d['root']['streams']['stdout'], 262144)
    stderr = _hex(d['root']['streams']['stderr'], 4096)
    rows = d['metadata']
    require(type(rows) is list and 0 < len(rows) <= 256, 'metadata_count')
    metadata, kernel, censuses, pids = [], [], [], {pid}
    for serial, row in enumerate(rows, 1):
        _keys(row, 'serial registry original streams request identity')
        require(type(row['serial']) is int and row['serial'] == serial, 'metadata_serial')
        census = row['request'] is None
        request = None if census else _hex(row['request'], 11)
        argv = PS if census else tuple(kernel_argv(pins.kernel_reader))
        child, child_status = _custody(row['registry'], row['original'], argv, start, end)
        require(child not in pids and child_status == 0, 'metadata_unique_success')
        pids.add(child)
        _identity(row['identity'], child, pins, census)
        _keys(row['streams'], 'stdout stderr')
        data = _hex(row['streams']['stdout'], 262144)
        require(_hex(row['streams']['stderr'], 4096) == b'', 'metadata_stderr')
        decoded = None
        if census:
            censuses.append(_parse(parse_census, data))
        else:
            require(re.fullmatch(rb'[1-9][0-9]{0,9}\n', request) is not None,
                    'kernel_pid_request')
            target = _integer(int(request[:-1]), maximum=2**31-1)
            decoded = _parse(decode_kernel, data, target)
            kernel.append(decoded)
        metadata.append(Metadata(serial, child, request, data,
                                  None if decoded is None else tuple(sorted(decoded.items()))))
    chain = _chain(d, pid, pins, kernel, censuses)
    return Transcript(raw, pid, status, stdout, stderr, tuple(metadata), chain,
                      tuple(tuple(sorted(r.items())) for r in d['final_census']))


def _parse(parser, *arguments):
    try:
        return parser(*arguments)
    except Refusal as exc:
        raise CustodyError('collector_capture:raw_parser_refusal') from exc


def _chain_rows(chain, pins):
    require(type(chain) is list and 2 <= len(chain) <= 4, 'bound_chain')
    for row in chain:
        _keys(row, 'pid ppid uid birth boot path alive')
        _integer(row['pid'], maximum=2**31-1)
        _integer(row['ppid'], maximum=2**31-1)
        require(type(row['uid']) is int and row['uid'] == 0 and row['alive'] is True
                and type(row['boot']) is str and row['boot'] == pins.binding.boot
                and type(row['path']) is str
                and row['path'] in ('/usr/bin/sudo', '/usr/bin/fs_usage')
                and type(row['birth']) is list and len(row['birth']) == 2,
                'chain_identity_types')
        _integer(row['birth'][0])
        _integer(row['birth'][1], 0, 999999)


def _chain(d, pid, pins, kernel, censuses):
    chain = d['chain']
    _chain_rows(chain, pins)
    require(tracer_chain(chain, pid, pins.binding.boot) is not None, 'bound_chain')
    require(chain[0]['pid'] == pid and chain[0]['ppid'] == pins.supervisor_pid
            and chain[0]['path'] == '/usr/bin/sudo', 'root_original_only')
    for row in chain:
        require(any(k['pid'] == row['pid'] and k['parent'] == row['ppid']
                and k['uid'] == 0 and k['boot'] == row['boot']
                and [k['start_seconds'], k['start_microseconds']] == row['birth'] for k in kernel),
                'chain_kernel_corroboration')
        require(any(any(r['pid'] == row['pid'] and r['ppid'] == row['ppid']
                and r['uid'] == row['uid'] and r['comm'] == row['path'] for r in census)
                for census in censuses), 'chain_path_corroboration')
    require(type(d['candidates']) is list and d['candidates']
            and all(type(r) is dict and type(r.get('pid')) is int for r in d['candidates']),
            'candidate_roster')
    known = {r['pid'] for r in d['candidates']} | {r['pid'] for r in chain}
    require(type(d['final_census']) is list and censuses and censuses[-1] == d['final_census']
            and all(r['pid'] not in known and r['ppid'] not in known
                    for r in censuses[-1]), 'final_raw_census')
    return tuple(tuple((k, tuple(v) if type(v) is list else v)
                       for k, v in sorted(r.items())) for r in chain)
