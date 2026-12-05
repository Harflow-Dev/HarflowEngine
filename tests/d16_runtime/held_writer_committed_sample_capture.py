"""Closed checkpoint-capture mapping; no acquisition or custody authority."""
from dataclasses import dataclass
import hashlib
import json
import math
import re

from .held_writer_checkpoint import observe, Projection
from .policy import CustodyError, Identity

CAP = 16 * 1024 * 1024
RAW_CAP = 1024 * 1024
_CAPTURE = ('start_ns end_ns writer_before writer_after root_before root_after '
            'marker_before marker_after stdout_descriptor checkpoint')
_ROLE = ('uid pid ppid pgid session executable boot start_seconds start_microseconds zombie')
_BINDING = 'generation task attempt operation oracle shared_memory_rebuild_possible'
_NUMBERS = ('stdout_offset stderr_offset obligations descendants normalized_event_bytes '
            'omitted_events lifecycle_revision ownership_revision ownership_phase').split()
_FLAGS = ('result_committed drained input_closed loss observation_gap '
          'event_projection_truncated requirement shared_memory_rebuild_possible').split()
_CP = set(_NUMBERS + _FLAGS + ['exit', 'descendant_scan', 'stdout', 'stderr',
    'observed_at', 'binding', 'owner', 'fake', 'observation_source', 'database_identity'])


def require(value, reason):
    if not value:
        raise CustodyError('sample_capture:' + reason)


@dataclass(frozen=True)
class Decoded:
    capture: dict
    projection: Projection
    sha256: str


def _keys(value, keys):
    expected = set(keys.split()) if type(keys) is str else set(keys)
    require(type(value) is dict and set(value) == expected, 'exact_keys')


def _int(value, high=2**63-1):
    require(type(value) is int and 0 <= value <= high, 'integer')
    return value


def _text(value, cap=4096):
    require(type(value) is str and 0 < len(value) <= cap and '\x00' not in value, 'text')
    return value


def _binding(value):
    _keys(value, _BINDING)
    for key in ('generation', 'task', 'attempt', 'operation', 'oracle'):
        _text(value[key], 64)
    require(type(value['shared_memory_rebuild_possible']) is bool, 'binding_flag')
    return dict(value)


def _role(value):
    _keys(value, _ROLE)
    for key in ('uid', 'pid', 'ppid', 'pgid', 'session', 'start_seconds', 'start_microseconds'):
        _int(value[key])
    _text(value['executable']); _text(value['boot'], 36)
    require(type(value['zombie']) is bool, 'role_flag')
    return dict(value)


def _layout(value):
    _keys(value, 'path device inode kind')
    _text(value['path']); _text(value['kind'], 16)
    _int(value['device']); _int(value['inode'])
    return dict(value)


def _descriptor(value):
    _keys(value, 'path device inode fd access')
    _text(value['path']); _text(value['access'], 1)
    for key in ('device', 'inode', 'fd'):
        _int(value[key])
    return dict(value)


def _identity(value, writing):
    if writing:
        require(type(value) is Identity, 'identity_class')
        return dict(pid=value.pid, start_seconds=value.start_seconds,
                    start_microseconds=value.start_microseconds, boot_uuid=value.boot_uuid)
    _keys(value, 'pid start_seconds start_microseconds boot_uuid')
    for key in ('pid', 'start_seconds', 'start_microseconds'):
        _int(value[key])
    _text(value['boot_uuid'], 36)
    result = Identity(value['pid'], value['start_seconds'], value['start_microseconds'], value['boot_uuid'])
    require(result.boot_uuid == value['boot_uuid'], 'canonical_identity_boot')
    return result


def _clock(value, writing):
    if writing:
        require(type(value) in (int, float), 'clock_type')
        if type(value) is int:
            return dict(kind='int', value=_int(value))
        require(math.isfinite(value), 'finite_clock')
        return dict(kind='float', value=repr(value))
    _keys(value, 'kind value')
    if value['kind'] == 'int':
        return _int(value['value'])
    require(value['kind'] == 'float' and type(value['value']) is str
            and len(value['value']) <= 32, 'float_clock')
    try:
        result = float(value['value'])
    except ValueError as exc:
        raise CustodyError('sample_capture:float_clock') from exc
    require(math.isfinite(result) and repr(result) == value['value'], 'canonical_float')
    return result


def _raw(value, writing):
    _keys(value, 'device inode length sha256 data')
    for key in ('device', 'inode', 'length'):
        _int(value[key])
    require(type(value['sha256']) is str
            and re.fullmatch('[0-9a-f]{64}', value['sha256']) is not None, 'raw_digest')
    data = value['data']
    if writing:
        require(type(data) is bytes and len(data) <= RAW_CAP, 'raw_bytes')
    else:
        require(type(data) is str and len(data) <= 2*RAW_CAP and len(data) % 2 == 0
                and re.fullmatch('[0-9a-f]*', data) is not None, 'raw_hex')
        data = bytes.fromhex(data)
    require(value['length'] == len(data) and hashlib.sha256(data).hexdigest() == value['sha256'],
            'raw_length_digest')
    return dict(device=value['device'], inode=value['inode'], length=value['length'],
                sha256=value['sha256'], data=data.hex() if writing else data)


def _checkpoint(value, writing):
    _keys(value, _CP)
    result = {name: _int(value[name]) for name in _NUMBERS}
    for name in _FLAGS:
        require(type(value[name]) is bool, 'checkpoint_flag')
        result[name] = value[name]
    require(all(value[name] is False for name in
                ('result_committed', 'drained', 'loss', 'observation_gap',
                 'event_projection_truncated'))
            and value['shared_memory_rebuild_possible'] is True
            and value['obligations'] in (0, 1, 2) and value['omitted_events'] == 0
            and value['normalized_event_bytes'] <= 64*1024*1024-65536
            and value['stdout_offset']+value['stderr_offset'] <= 64*1024*1024,
            'pre_result_checkpoint')
    require(value['exit'] == 'unobserved' and value['observation_source'] ==
            'schema9-lifecycle-ownership-v1', 'checkpoint_source')
    result.update(exit=value['exit'], observation_source=value['observation_source'])
    scan = value['descendant_scan']
    require(scan is None or (type(scan) is str and re.fullmatch('[0-9a-f]{32}', scan)
            is not None), 'descendant_scan')
    require(value['descendants'] == 0 or scan is not None, 'descendant_scan_binding')
    result['descendant_scan'] = scan
    for name in ('stdout', 'stderr'):
        result[name] = _raw(value[name], writing)
    for name in ('owner', 'fake'):
        result[name] = _identity(value[name], writing)
    pair = value['database_identity']
    require(type(pair) in ((tuple, list) if writing else (list,)) and len(pair) == 2,
            'database_pair')
    pair = tuple(_int(v) for v in pair)
    result['database_identity'] = list(pair) if writing else pair
    result['binding'] = _binding(value['binding'])
    result['observed_at'] = _clock(value['observed_at'], writing)
    return result


def _capture(value, writing):
    _keys(value, _CAPTURE)
    result = dict(start_ns=_int(value['start_ns']), end_ns=_int(value['end_ns']))
    for name in ('writer_before', 'writer_after'):
        result[name] = _role(value[name])
    for name in ('root_before', 'root_after', 'marker_before', 'marker_after'):
        result[name] = _layout(value[name])
    result['stdout_descriptor'] = _descriptor(value['stdout_descriptor'])
    result['checkpoint'] = _checkpoint(value['checkpoint'], writing)
    return result


def _canonical(value):
    raw = json.dumps(value, sort_keys=True, separators=(',', ':'),
                     ensure_ascii=True, allow_nan=False).encode('ascii')
    require(0 < len(raw) <= CAP, 'file_cap')
    return raw


def _pairs(items):
    result = {}
    for key, value in items:
        require(key not in result, 'duplicate_key')
        result[key] = value
    return result


def encode(capture, *, pinned):
    """Map only an actual capture shape, recomputing its checkpoint projection."""
    value = _capture(capture, True)
    observe(pinned, capture)
    return _canonical(dict(schema='d16-held-sample-capture-v1', capture=value))


def decode(raw, *, pinned):
    """Restore bytes and exact Identity values and recompute against ready pins."""
    require(type(raw) is bytes and 0 < len(raw) <= CAP, 'file_cap')
    try:
        value = json.loads(raw.decode('ascii'), object_pairs_hook=_pairs,
            parse_constant=lambda x: (_ for _ in ()).throw(CustodyError('sample_capture:constant')))
    except (ValueError, TypeError, UnicodeError, RecursionError) as exc:
        raise CustodyError('sample_capture:encoding') from exc
    _keys(value, 'schema capture')
    require(value['schema'] == 'd16-held-sample-capture-v1', 'schema')
    capture = _capture(value['capture'], False)
    projection = observe(pinned, capture)
    require(_canonical(value) == raw and encode(capture, pinned=pinned) == raw, 'roundtrip')
    return Decoded(capture, projection, hashlib.sha256(raw).hexdigest())


def digest(capture, *, pinned):
    return hashlib.sha256(encode(capture, pinned=pinned)).hexdigest()
