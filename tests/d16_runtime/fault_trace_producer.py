"""Pure verification of externally corroborated synthetic producer evidence.

This consumer establishes structural consistency, never live provenance.
"""

import hashlib
import re

from . import fault_trace as oracle
from .fault_trace_projection import digest, path, project_writes

_KEYS = {'capture', 'rows', 'registered', 'before', 'after', 'lifetime', 'clock', 'workload', 'access'}
_CAPTURE = {'argv', 'raw_stdout', 'stderr', 'exit_code', 'timed_out', 'truncated', 'drop_count', 'collector_status'}
_LIFETIME = {'identity', 'capture_sha256', 'start_us', 'end_us', 'coverage', 'registered_us', 'before_us', 'after_us'}
_WORKLOAD = {'expected_nonce', 'prepared_nonce', 'released_nonce', 'expected_sha256', 'released_sha256', 'byte_count', 'release_count', 'release_sample', 'terminal_sample', 'result_gate_before', 'result_gate_after', 'expected_readiness_path'}
_BOOKENDS = ('registered', 'before', 'after')
_SAMPLE = {'wall_epoch_us', 'monotonic_us', 'utc_offset_minutes'}


def _closed(value, keys):
    return type(value) is dict and set(value) == keys


def _refuse(reason):
    return {'verdict': 'refused', 'reason': reason, 'oracle': None, 'write_row_indexes': []}


def _shape(document):
    if not _closed(document, _KEYS):
        return False
    capture = document['capture']
    return (_closed(capture, _CAPTURE) and type(capture['argv']) is list
            and len(capture['argv']) == 9
            and all(type(arg) is str and len(arg) <= 64 for arg in capture['argv'])
            and type(capture['raw_stdout']) is bytes and len(capture['raw_stdout']) <= 262_144
            and type(capture['stderr']) is bytes and len(capture['stderr']) <= 4096
            and oracle._integer(capture['exit_code'], -(1 << 63))
            and type(capture['timed_out']) is bool and type(capture['truncated']) is bool
            and oracle._integer(capture['drop_count']) and type(capture['collector_status']) is str)


def _identities(document):
    items = [document[key] for key in _BOOKENDS]
    lifetime = document['lifetime']
    if (type(lifetime) is dict and type(lifetime.get('identity')) is dict
            and lifetime['identity'].get('writable') is not True):
        return False
    return (all(oracle._identity(item) and path(item['path']) and path(item['executable']) for item in items)
            and items[0] == items[1] == items[2]
            and document['capture']['argv'] == oracle._ARGV + [str(items[0]['pid'])])


def _access(document):
    access, identity = document['access'], document['registered']
    if not _closed(access, set(_BOOKENDS)):
        return False
    for key in _BOOKENDS:
        item = access[key]
        if (not _closed(item, {'pid', 'fd', 'mode', 'evidence_source'})
                or not oracle._integer(item['pid'], 1) or item['pid'] != identity['pid']
                or not oracle._integer(item['fd']) or item['fd'] != identity['fd']
                or type(item['mode']) is not str or item['mode'] not in ('w', 'u')
                or item['evidence_source'] != 'lsof-field-a'):
            return False
    return True


def _sample(value):
    return (_closed(value, _SAMPLE)
            and oracle._integer(value['wall_epoch_us'], -(1 << 63))
            and oracle._integer(value['monotonic_us'])
            and oracle._integer(value['utc_offset_minutes'], -1439, 1439))


def _clock(document):
    clock, workload = document['clock'], document['workload']
    if not _closed(clock, {'start_sample', 'end_sample'}) or type(workload) is not dict:
        return None
    samples = [clock['start_sample'], workload.get('release_sample'), workload.get('terminal_sample'), clock['end_sample']]
    if not all(_sample(sample) for sample in samples):
        return None
    offset = samples[0]['utc_offset_minutes']
    local = [sample['wall_epoch_us'] + offset * 60_000_000 for sample in samples]
    if any(sample['utc_offset_minutes'] != offset for sample in samples) or len({time // oracle._DAY_US for time in local}) != 1:
        return None
    for left, right in zip(samples, samples[1:]):
        wall = right['wall_epoch_us'] - left['wall_epoch_us']
        mono = right['monotonic_us'] - left['monotonic_us']
        if wall <= 0 or mono <= 0 or abs(wall - mono) > 1000:
            return None
    wall_delta = samples[-1]['wall_epoch_us'] - samples[0]['wall_epoch_us']
    monotonic_delta = samples[-1]['monotonic_us'] - samples[0]['monotonic_us']
    if abs(wall_delta - monotonic_delta) > 1000:
        return None
    times = [time % oracle._DAY_US for time in local]
    if any(not times[0] <= row['timestamp_us'] <= times[3] for row in document['rows']):
        return None
    fd = document['registered']['fd']
    if any(row['fd'] == fd and row['kind'] != 'readiness'
           and any(abs(row['timestamp_us'] - edge) <= 1000 for edge in times[1:3])
           for row in document['rows']):
        return None
    return times


def _workload(workload):
    if not _closed(workload, _WORKLOAD):
        return False
    nonce = workload['expected_nonce']
    return (type(nonce) is str and re.fullmatch('[0-9a-f]{32}', nonce) is not None
            and nonce != '0' * 32 and nonce == workload['prepared_nonce'] == workload['released_nonce']
            and digest(workload['expected_sha256']) and workload['expected_sha256'] == workload['released_sha256']
            and oracle._integer(workload['byte_count'], 1, 65_536)
            and oracle._integer(workload['release_count'], 1, 1)
            and workload['result_gate_before'] == workload['result_gate_after'] == 'held'
            and path(workload['expected_readiness_path']))


def _lifetime(document, times):
    lifetime = document['lifetime']
    if not _closed(lifetime, _LIFETIME):
        return False
    if (not oracle._identity(lifetime['identity']) or lifetime['identity'] != document['registered']
            or not digest(lifetime['capture_sha256'])
            or lifetime['capture_sha256'] != hashlib.sha256(document['capture']['raw_stdout']).hexdigest()
            or lifetime['coverage'] != 'corroborated'
            or not all(oracle._integer(lifetime[key]) for key in ('start_us', 'end_us', 'registered_us', 'before_us', 'after_us'))):
        return False
    start, release, terminal, end = times
    if not (start <= lifetime['start_us'] <= lifetime['registered_us'] <= lifetime['before_us']
            < release < terminal <= lifetime['after_us'] <= lifetime['end_us'] <= end):
        return False
    for row in document['rows']:
        if not lifetime['registered_us'] <= row['timestamp_us'] <= lifetime['after_us']:
            continue
        if row['op'].startswith(('dup', 'fcntl')):
            return False
        if row['kind'] != 'fd_lifecycle':
            continue
        if (row['fd'] is None or row['op'].startswith(('dup', 'fcntl'))
                or row['fd'] == document['registered']['fd']):
            return False
    return True


def _readiness(document, times):
    rows = [row for row in document['rows'] if row['kind'] == 'readiness']
    if len(rows) != 1:
        return None
    row, lifetime = rows[0], document['lifetime']
    release, terminal = times[1:3]
    if (row['op'] != 'open' or row['errno'] != 0
            or row['pid'] != document['registered']['pid'] or row['fd'] == document['registered']['fd']
            or row['path'] != document['workload']['expected_readiness_path']
            or row['timestamp_us'] == 0
            or not lifetime['registered_us'] <= row['timestamp_us'] < release
            or release - row['timestamp_us'] <= 1000 or terminal - row['timestamp_us'] <= 1000
            or terminal - row['timestamp_us'] > 5_000_000):
        return None
    return row['timestamp_us']


def evaluate(document):
    """Return the exact four-key producer result in reviewed refusal order."""
    if not _shape(document):
        return _refuse('producer_input')
    capture = document['capture']
    if (capture['exit_code'] != 0 or capture['stderr'] or capture['timed_out']
            or capture['truncated'] or capture['drop_count'] != 0 or capture['collector_status'] != 'complete'):
        return _refuse('producer_capture')
    try:
        projection, indexes = project_writes(capture['raw_stdout'], document['rows'])
    except ValueError:
        return _refuse('producer_projection')
    if not _identities(document):
        return _refuse('producer_identity')
    if any(row['pid'] != document['registered']['pid'] for row in document['rows']):
        return _refuse('producer_identity')
    if not _access(document):
        return _refuse('producer_access')
    times = _clock(document)
    if times is None:
        return _refuse('producer_clock')
    if not _workload(document['workload']):
        return _refuse('producer_workload')
    if not _lifetime(document, times):
        return _refuse('producer_lifetime')
    readiness = _readiness(document, times)
    if readiness is None:
        return _refuse('producer_readiness')
    lifetime = document['lifetime']
    nonwrite_error = any(row['kind'] == 'target_nonwrite_error'
                         and row['fd'] == document['registered']['fd']
                         and lifetime['registered_us'] <= row['timestamp_us'] <= lifetime['after_us']
                         for row in document['rows'])
    checked = {key: document[key] for key in _BOOKENDS}
    checked.update(argv=capture['argv'], stderr=capture['stderr'], exit_code=capture['exit_code'],
                   write_stdout=projection, readiness_us=readiness, start_us=times[1], end_us=times[2],
                   integrity_verified=True, clock_verified=True, fd_lifetime_verified=True,
                   nonempty_workload_verified=True, nonwrite_target_error=nonwrite_error)
    result = oracle.evaluate(checked)
    return {'verdict': result['verdict'], 'reason': result['reason'], 'oracle': result, 'write_row_indexes': indexes}
