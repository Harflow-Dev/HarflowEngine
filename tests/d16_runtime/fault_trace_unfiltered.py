"""Pure R2 installed-format projection; display context supplies no custody proof."""

import hashlib
import re

from . import pid_trace_decode as decoder
from .fault_trace_projection import path
from .pid_trace_host import Framer

_TOOL = 'd13fc7a0b33d90cc6b7d6b2fcc544a296d7fe54da2ef98269169d7cb5f333f8d'
_OPS = {'open', 'close', 'read', 'select', 'write', 'fcntl', 'dup2', 'WrData[S]'}
_MODES = {'RW______F__X___', 'R_______F__X___'}


def _profile(argv, expected_pid, tool_sha256):
    if (type(expected_pid) is not int or not 1 <= expected_pid <= (1 << 31) - 1
            or type(tool_sha256) is not str or len(tool_sha256) != 64
            or tool_sha256 != _TOOL or type(argv) is not list or len(argv) != 7
            or any(type(arg) is not str or len(arg) > 64 for arg in argv)):
        raise ValueError('profile')
    if argv != ['/usr/bin/sudo', '-n', '/usr/bin/fs_usage', '-w', '-t', '5', str(expected_pid)]:
        raise ValueError('profile')


def _fields(row, body):
    op = row['op']
    if op == 'open':
        if row['open_mode'] not in _MODES or not path(row['path']):
            raise ValueError('row_format')
        return dict(returned_fd=row['fd'], mode=row['open_mode'], path=row['path'])
    if op == 'close':
        return dict(fd=row['fd'])
    if op == 'read':
        return dict(fd=row['fd'], returned_bytes=row['observed_b'])
    if op == 'select':
        return dict(ready_count=row['select_count'])
    if op == 'write':
        return dict(fd=row['fd'], returned_bytes=row['observed_b'], errno=row['errno'])
    if op == 'fcntl':
        if re.fullmatch(r'F=[0-9]+[ \t]+<(FULLFSYNC|SETLK|DUPFD)>', body) is None:
            raise ValueError('row_format')
        return dict(fd=row['fd'], command=row['command'])
    if op == 'dup2':
        if re.fullmatch(r'F=[0-9]+[ \t]+F=[0-9]+', body) is None:
            raise ValueError('row_format')
        return dict(old_fd=row['source'], returned_fd=row['target'])
    if (not path(row['device']) or not path(row['path'])
            or row['device'] == row['path']):
        raise ValueError('row_format')
    return dict(device=row['device'], block=row['disk_block'],
                completed_bytes=row['observed_b'], vnode_path=row['path'])


def _record(text, raw, index):
    try:
        row = decoder.decode_row(text, index)
        prefix = decoder._PREFIX.fullmatch(text)
        tail = decoder._TAIL.fullmatch(prefix[6]) if prefix else None
        if row['malformed'] or row['op'] not in _OPS or tail is None:
            raise ValueError('row_format')
        fields = _fields(row, tail[1])
    except (ValueError, KeyError, TypeError, IndexError) as exc:
        raise ValueError('row_format') from exc
    # The shared suffix already validated the printable final command/thread token.
    context = prefix[6][tail.end(1):].split()
    return dict(index=index, sha256=hashlib.sha256(raw).hexdigest(), raw=raw,
                timestamp_us=row['timestamp_us'], displayed_actor=context[-1],
                duration=tail['duration'], displayed_wait=len(context) == 3,
                kind='physical_completion' if row['op'] == 'WrData[S]' else 'syscall',
                op=row['op'], fields=fields)


def project(raw_stdout, *, argv, expected_pid, tool_sha256):
    """Project recorded inputs, without authenticating collection or scoring rows."""
    _profile(argv, expected_pid, tool_sha256)
    if type(raw_stdout) is not bytes or not 1 <= len(raw_stdout) <= 262144:
        raise ValueError('capture')
    framer = Framer()
    framer.feed(raw_stdout)
    framer.finish()
    if framer.failed or not framer.rows:
        raise ValueError('capture')
    rows, writes, indexes, previous = [], [], [], -1
    for index, text in enumerate(framer.rows):
        raw = text.encode('ascii') + b'\n'
        record = _record(text, raw, index)
        if record['timestamp_us'] < previous:
            raise ValueError('row_order')
        previous = record['timestamp_us']
        rows.append(record)
        if record['op'] == 'write':
            writes.append(raw)
            indexes.append(index)
    projected = b''.join(writes)
    if len(projected) > 65536:
        raise ValueError('projection_bounds')
    return dict(profile='r2-unfiltered-format-v1', selector_pid=expected_pid,
                capture_sha256=hashlib.sha256(raw_stdout).hexdigest(), rows=rows,
                write_stdout=projected, write_row_indexes=indexes)
