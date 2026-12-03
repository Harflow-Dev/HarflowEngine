"""Pure projection of closed, externally decoded trace evidence."""

import hashlib
import re

from . import fault_trace as oracle

_KEYS = {'index', 'sha256', 'timestamp_us', 'kind', 'pid', 'op', 'fd', 'path', 'errno'}
_KINDS = {'write', 'readiness', 'fd_lifecycle', 'target_nonwrite_error', 'other'}
_PREFIX = re.compile(r'([0-9]{2}):([0-9]{2}):([0-9]{2})\.([0-9]{6})[ \t]+([a-z][a-z0-9_]{0,47})(?:[ \t]|$)')
_KNOWN = {'open', 'open_nocancel', 'close', 'close_nocancel', 'dup', 'dup2', 'dup3', 'fcntl', 'fcntl_nocancel', 'fsync', 'fsync_nocancel', 'fdatasync', 'fdatasync_nocancel'}


def digest(value):
    return type(value) is str and re.fullmatch('[0-9a-f]{64}', value) is not None


def path(value):
    return oracle._path(value) and value.isascii() and all(32 <= ord(char) < 127 for char in value)


def _sensitive(op):
    return op.startswith(('open', 'close', 'dup', 'fcntl', 'fsync', 'fdatasync'))


def _write_family(op):
    return 'write' in op or op.startswith('lio_listio')


def _record(raw, row, index):
    if type(row) is not dict or set(row) != _KEYS:
        raise ValueError('row shape')
    if (not oracle._integer(row['index']) or row['index'] != index
            or not digest(row['sha256']) or row['sha256'] != hashlib.sha256(raw).hexdigest()
            or not oracle._integer(row['pid'], 1) or not oracle._integer(row['timestamp_us'])
            or type(row['kind']) is not str or row['kind'] not in _KINDS
            or type(row['op']) is not str
            or (row['fd'] is not None and not oracle._integer(row['fd']))
            or (row['errno'] is not None and not oracle._integer(row['errno']))
            or (row['path'] is not None and not path(row['path']))):
        raise ValueError('row values')
    text = raw[:-1].decode('ascii')
    match = _PREFIX.match(text)
    if match is None:
        raise ValueError('raw prefix')
    h, m, s, us = map(int, match.group(1, 2, 3, 4))
    timestamp = ((h * 60 + m) * 60 + s) * 1_000_000 + us
    if h > 23 or m > 59 or s > 59 or timestamp != row['timestamp_us'] or match[5] != row['op']:
        raise ValueError('raw metadata')
    op, kind = row['op'], row['kind']
    if _write_family(op):
        parsed = oracle._parse_line(text, index)
        if (parsed is None or kind != 'write' or row['path'] is not None
                or row['fd'] != parsed['fd'] or row['errno'] != parsed['errno']):
            raise ValueError('write semantics')
        return
    if kind == 'write' or (_sensitive(op) and op not in _KNOWN):
        raise ValueError('unsupported semantics')
    if kind == 'readiness':
        if op != 'open' or row['errno'] != 0 or row['fd'] is None or row['path'] is None:
            raise ValueError('readiness semantics')
    elif kind == 'fd_lifecycle':
        if not _sensitive(op) or row['errno'] is None:
            raise ValueError('lifecycle semantics')
        if not op.startswith('open') and row['path'] is not None:
            raise ValueError('unused lifecycle path')
        if op.startswith(('fsync', 'fdatasync')) and row['errno'] > 0 and row['fd'] is None:
            raise ValueError('sync error')
        if op.startswith('open') and row['errno'] > 0 and row['fd'] is not None:
            raise ValueError('failed open descriptor')
    elif kind == 'target_nonwrite_error':
        if (not op.startswith(('close', 'dup', 'fcntl', 'fsync', 'fdatasync'))
                or row['fd'] is None or row['errno'] is None or row['errno'] == 0 or row['path'] is not None):
            raise ValueError('target error semantics')
    elif _sensitive(op) or any(row[key] is not None for key in ('fd', 'path', 'errno')):
        raise ValueError('other semantics')


def project_writes(raw_stdout, rows):
    """Return exact write bytes and source indices, or raise ValueError."""
    if (type(raw_stdout) is not bytes or not 0 < len(raw_stdout) <= 262_144
            or not raw_stdout.endswith(b'\n') or type(rows) is not list):
        raise ValueError('capture bounds')
    raw_rows = raw_stdout.splitlines(keepends=True)
    if not 0 < len(raw_rows) <= 1024 or len(rows) != len(raw_rows):
        raise ValueError('row coverage')
    projection, indexes, previous = [], [], -1
    for index, (raw, row) in enumerate(zip(raw_rows, rows)):
        if (len(raw) > 1024 or not raw.endswith(b'\n')
                or any(byte not in (9, 10) and not 32 <= byte < 127 for byte in raw)):
            raise ValueError('row bounds')
        try:
            _record(raw, row, index)
        except (UnicodeError, OverflowError) as error:
            raise ValueError('row encoding') from error
        if row['timestamp_us'] <= previous:
            raise ValueError('row order')
        previous = row['timestamp_us']
        if row['kind'] == 'write':
            projection.append(raw)
            indexes.append(index)
    result = b''.join(projection)
    if len(result) > 65_536 or oracle._parse(result) is None:
        raise ValueError('projection bounds')
    return result, indexes
