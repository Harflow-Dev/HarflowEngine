"""Bounded query-only schema-9 lifecycle observation for disposable D16 cases."""
import hashlib
import os
from pathlib import Path
import re
import sqlite3
import stat
import time
from .binding import _identity
from .policy import CustodyError

CAP = 1024 * 1024


class PublicationPending(CustodyError):
    """Expected asynchronous publication progress only."""


def _open(base, path):
    base, path = Path(base), Path(path)
    if (not path.is_relative_to(base) or base.resolve(strict=True) != base
            or '..' in path.parts or not path.name):
        raise CustodyError('raw path outside case')
    descriptor = os.open(base, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        for part in path.relative_to(base).parts[:-1]:
            child = os.open(part, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW,
                            dir_fd=descriptor)
            os.close(descriptor)
            descriptor = child
        return os.open(path.name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=descriptor)
    finally:
        os.close(descriptor)


def file_identity(base, path):
    descriptor = _open(base, path)
    try:
        value = os.fstat(descriptor)
        if not stat.S_ISREG(value.st_mode):
            raise CustodyError('file type')
        return value.st_dev, value.st_ino
    finally:
        os.close(descriptor)


def snapshot(base, path):
    path = Path(path)
    descriptor = _open(base, path)
    try:
        before = os.fstat(descriptor)
        if not stat.S_ISREG(before.st_mode) or before.st_size > CAP:
            raise CustodyError('raw file type/size')
        data = bytearray()
        while len(data) <= CAP:
            chunk = os.read(descriptor, min(65536, CAP + 1 - len(data)))
            if not chunk:
                break
            data.extend(chunk)
        after = os.fstat(descriptor)
        key = lambda value: (value.st_dev, value.st_ino, value.st_size, value.st_mtime_ns)
        if ((before.st_dev, before.st_ino) != (after.st_dev, after.st_ino)
                or file_identity(base, path) != (after.st_dev, after.st_ino)
                or after.st_size < before.st_size):
            raise CustodyError('unstable raw identity or truncation')
        if key(before) != key(after) or len(data) != after.st_size:
            raise PublicationPending('raw append in progress')
        return dict(device=after.st_dev, inode=after.st_ino, length=len(data),
                    sha256=hashlib.sha256(data).hexdigest(), data=bytes(data))
    finally:
        os.close(descriptor)


def _unsigned(text):
    if not re.fullmatch('0|[1-9][0-9]*', text) or len(text) > 20:
        raise CustodyError('invalid lifecycle observation')
    value = int(text)
    if value > 18446744073709551615:
        raise CustodyError('invalid lifecycle observation')
    return value


def _process(text):
    try:
        value = _identity(text)
    except (ValueError, TypeError, AttributeError) as exc:
        raise CustodyError('invalid lifecycle identity') from exc
    canonical = f'{value.pid}:{value.start_seconds}:{value.start_microseconds}:{value.boot_uuid}'
    if text != canonical:
        raise CustodyError('invalid lifecycle identity')
    return value


def _witness(text, stdout_end):
    parts = text.split(';')
    fields = parts[0].split(':')
    if (len(parts) > 65 or len(fields) != 4
            or not re.fullmatch('[0-9a-f]{32}', fields[0])
            or not re.fullmatch('[0-9a-f]{64}', fields[1])
            or not _unsigned(fields[2]) <= _unsigned(fields[3]) <= stdout_end):
        raise CustodyError('invalid lifecycle observation')
    for item in parts[1:]:
        if not re.fullmatch('[0-9a-f]{32}:[01]', item):
            raise CustodyError('invalid lifecycle observation')


def decode_observation(text):
    """Decode the bounded canonical pre-result subset; no per-stream EOF exists."""
    if not isinstance(text, str) or len(text.encode('utf-8')) > 16384:
        raise CustodyError('invalid lifecycle observation')
    fields = text.split('\n')
    if not 15 <= len(fields) <= 79:
        raise CustodyError('invalid lifecycle observation')
    if fields[0] != '-' or fields[1] != 'u' or any(fields[i] != '0' for i in (2, 4, 7, 8)):
        raise CustodyError('non-pre-result lifecycle observation')
    if any(fields[i] not in ('0', '1') for i in (3, 10)) or fields[9] not in ('0', '1', '2'):
        raise CustodyError('invalid lifecycle observation')
    stdout, stderr, normalized, omitted = (_unsigned(fields[i]) for i in (5, 6, 12, 13))
    if stdout + stderr > 64 * 1024 * 1024 or normalized > 64 * 1024 * 1024 - 65536 or omitted:
        raise CustodyError('invalid lifecycle observation')
    if fields[11] != '-' and not re.fullmatch('[0-9a-f]{32}', fields[11]):
        raise CustodyError('invalid lifecycle observation')
    if fields[14] != '-':
        _witness(fields[14], stdout)
    elif fields[9] != '0':
        raise CustodyError('invalid lifecycle observation')
    descendants = [_process(value) for value in fields[15:]]
    if descendants and fields[11] == '-':
        raise CustodyError('invalid lifecycle observation')
    return dict(stdout_offset=stdout, stderr_offset=stderr, result_committed=False,
                exit='unobserved', drained=False, input_closed=fields[3] == '1', loss=False,
                observation_gap=False, event_projection_truncated=False, obligations=int(fields[9]),
                requirement=fields[10] == '1', descendant_scan=None if fields[11] == '-' else fields[11],
                descendants=len(descendants), normalized_event_bytes=normalized, omitted_events=omitted)


def _metadata(connection, generation):
    rows = connection.execute(
        "SELECT CASE WHEN typeof(singleton)='integer' AND singleton=1 "
        "AND typeof(version)='integer' AND version=1 AND typeof(generation)='text' "
        "AND length(CAST(generation AS BLOB))=32 THEN generation END "
        "FROM ownership_meta LIMIT 2").fetchall()
    identity = connection.execute(
        "SELECT CASE WHEN typeof(singleton)='integer' AND singleton=1 "
        "AND typeof(generation)='text' AND length(CAST(generation AS BLOB))=32 "
        "THEN generation END FROM store_identity LIMIT 2").fetchall()
    if rows != [(generation,)] or identity != [(generation,)]:
        raise CustodyError('ownership generation/version pin')


def _lifecycle_row(connection, task):
    text = {'l.task': (1, 64), 'l.operation': (32, 32), 'l.attempt': (32, 32),
            'l.generation': (32, 32), 'o.attempt': (32, 32), 'o.generation': (32, 32),
            'o.owner_process': (1, 128), 'o.child': (1, 128), 'l.observation': (1, 16384)}
    numbers = ('l.revision', 'o.revision', 'o.phase', 'o.cancelled')
    guards = [f"typeof({key})='text' AND length(CAST({key} AS BLOB)) BETWEEN {low} AND {high}"
              for key, (low, high) in text.items()]
    guards += [f"typeof({key})='integer' AND {key}>=0" for key in numbers]
    guards += [f'l.{key} IS NULL' for key in ('cancel_seq', 'cancel_reason', 'cancel_at')]
    guard = ' AND '.join(guards)
    columns = [f'CASE WHEN {guard} THEN {key} END' for key in (*text, *numbers)]
    rows = connection.execute('SELECT ' + ','.join(columns) +
                              ' FROM lifecycle_records l JOIN ownership_records o '
                              'ON o.operation=l.operation WHERE l.task=? LIMIT 2', (task,)).fetchall()
    if not rows:
        raise PublicationPending('lifecycle not published')
    if len(rows) != 1 or any(value is None for value in rows[0]):
        raise CustodyError('lifecycle binding/types differ')
    return dict(zip((*text, *numbers), rows[0]))


def _record(database, binding, roles):
    connection = sqlite3.connect(database.as_uri() + '?mode=ro', uri=True, timeout=0)
    try:
        connection.execute('PRAGMA query_only=ON')
        connection.execute('BEGIN')
        if connection.execute('PRAGMA user_version').fetchone() != (9,):
            raise CustodyError('lifecycle schema pin')
        _metadata(connection, binding['generation'])
        row = _lifecycle_row(connection, binding['task'])
        if (any(row['l.' + key] != binding[key] for key in ('task', 'operation', 'attempt', 'generation'))
                or row['o.attempt'] != binding['attempt'] or row['o.generation'] != binding['generation']
                or _process(row['o.owner_process']) != roles['owner']['identity']
                or _process(row['o.child']) != roles['fake']['identity']
                or row['o.cancelled'] != 0 or row['o.phase'] not in (2, 3)):
            raise CustodyError('lifecycle binding/types differ')
        result = decode_observation(row['l.observation'])
        result.update(lifecycle_revision=row['l.revision'], ownership_revision=row['o.revision'],
                      ownership_phase=row['o.phase'])
        return result
    finally:
        connection.close()


def checkpoint(base, binding, roles, previous=None, mounted_layout=None):
    base = Path(base)
    if mounted_layout is not None:
        from .mounted_layout import layout_checkpoint
        layout_checkpoint(base, mounted_layout)
    if any(not isinstance(binding.get(key), str)
           or not re.fullmatch('[A-Za-z0-9_-]{1,64}', binding[key])
           for key in ('task', 'attempt', 'generation', 'operation')):
        raise CustodyError('lifecycle binding path components')
    if any(not re.fullmatch('[0-9a-f]{32}', binding[key])
           for key in ('attempt', 'generation', 'operation')):
        raise CustodyError('lifecycle binding path components')
    database = base / 'state' / 'store.sqlite3'
    # Validate every path component before SQLite opens its query-only connection.
    database_identity = file_identity(base, database)
    try:
        result = _record(database, binding, roles)
    except sqlite3.OperationalError as exc:
        errorcode = getattr(exc, 'sqlite_errorcode', None)
        if type(errorcode) is int and errorcode & 0xff in (sqlite3.SQLITE_BUSY, sqlite3.SQLITE_LOCKED):
            raise PublicationPending('lifecycle database busy') from exc
        raise CustodyError('lifecycle query failed') from exc
    except sqlite3.Error as exc:
        raise CustodyError('lifecycle query failed') from exc
    if file_identity(base, database) != database_identity:
        raise CustodyError('database identity changed')
    payload = base / 'state' / 'private-payload' / binding['generation'] / binding['task'] / binding['attempt']
    root_device = base.stat().st_dev
    for stream in ('stdout', 'stderr'):
        value = snapshot(base, payload / (stream + '.raw'))
        expected_device = (mounted_layout['payload']['device'] if mounted_layout else root_device)
        if value['device'] != expected_device or database_identity[0] != root_device:
            raise CustodyError('healthy no-image layout differs')
        if result[stream + '_offset'] > value['length']:
            raise CustodyError('lifecycle offset beyond raw')
        if result[stream + '_offset'] < value['length']:
            raise PublicationPending('lifecycle offset behind raw')
        result[stream] = value
    if result['stderr_offset'] or result['stderr']['length']:
        raise CustodyError('stderr present during stdout interval')
    if not result['stdout_offset']:
        raise PublicationPending('baseline stdout pending')
    if previous is not None:
        if previous['database_identity'] != database_identity:
            raise CustodyError('database identity changed between checkpoints')
        if any((result[stream]['device'], result[stream]['inode']) !=
               (previous[stream]['device'], previous[stream]['inode'])
               for stream in ('stdout', 'stderr')):
            raise CustodyError('raw identity changed between checkpoints')
        if result['stdout']['length'] < previous['stdout']['length']:
            raise CustodyError('stdout truncated')
        if result['stderr'] != previous['stderr']:
            raise CustodyError('stderr changed during stdout interval')
        if result['stdout']['data'][:previous['stdout']['length']] != previous['stdout']['data']:
            raise CustodyError('stdout prefix changed')
        if (result['ownership_revision'] != previous['ownership_revision']
                or result['ownership_phase'] != previous['ownership_phase']):
            raise CustodyError('ownership changed between checkpoints')
        if result['lifecycle_revision'] < previous['lifecycle_revision']:
            raise CustodyError('lifecycle revision regressed')
        if (result['lifecycle_revision'] == previous['lifecycle_revision']
                or result['stdout_offset'] <= previous['stdout_offset']):
            raise PublicationPending('lifecycle progress pending')
    result.update(observed_at=time.monotonic(), binding=dict(binding),
                  owner=roles['owner']['identity'], fake=roles['fake']['identity'],
                  observation_source="schema9-lifecycle-ownership-v1", database_identity=database_identity,
                  shared_memory_rebuild_possible=True)
    if mounted_layout is not None:
        layout_checkpoint(base, mounted_layout)
    return result
