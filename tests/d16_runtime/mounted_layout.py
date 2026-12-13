"""Read-only bounded mount identity, inventory and healthy-layout checks."""
import os
from pathlib import Path
import re
import sqlite3
import stat
from .mounted_packet import identity, private_directory
from .output_capture import file_identity, snapshot, _metadata
from . import policy
from .policy import CustodyError

OS_METADATA = {'.fseventsd', '.Spotlight-V100', '.Trashes'}
RAW_NAMES = {'stdout.raw', 'stderr.raw', 'loss.raw', 'stdout.lock', 'stderr.lock', 'loss.lock'}


def validate_mapping(info, backing, mountpoint):
    images = info.get('images')
    if not isinstance(images, list) or any(not isinstance(row, dict) for row in images):
        raise CustodyError('image inventory unknown')
    matches = [row for row in images if row.get('image-path') == str(backing)
               or any(e.get('mount-point') == str(mountpoint) for e in row.get('system-entities', []))]
    if len(matches) != 1 or matches[0].get('image-path') != str(backing):
        raise CustodyError('image mapping missing or ambiguous')
    entities = [e for e in matches[0].get('system-entities', []) if 'mount-point' in e]
    if (len(entities) != 1 or entities[0].get('mount-point') != str(mountpoint)
            or not re.fullmatch('/dev/disk[0-9]+s[0-9]+', entities[0].get('dev-entry', ''))):
        raise CustodyError('mount mapping missing or ambiguous')
    return entities[0]['dev-entry']


def validate_volume(disk, device, mountpoint):
    uuid = disk.get('VolumeUUID', '')
    if (disk.get('DeviceNode') != device or disk.get('MountPoint') != str(mountpoint)
            or disk.get('FilesystemType') != 'apfs' or disk.get('Mounted') is False
            or not re.fullmatch('[0-9A-Fa-f]{8}(?:-[0-9A-Fa-f]{4}){3}-[0-9A-Fa-f]{12}', uuid)):
        raise CustodyError('APFS volume identity differs')
    return uuid.upper()


def capacity(path):
    value = os.statvfs(path)
    result = dict(available=value.f_bavail * value.f_frsize, total=value.f_blocks * value.f_frsize)
    if (result['available'] < 512 * 1024 * 1024 or result['total'] > 1024 ** 3
            or result['available'] > result['total']):
        raise CustodyError('healthy mounted capacity')
    return result


def _entries(path, maximum=8):
    result = []
    with os.scandir(path) as iterator:
        for item in iterator:
            if len(result) >= maximum or item.is_symlink():
                raise CustodyError('inventory bound or symlink')
            result.append(item.name)
    return sorted(result)


def inventory(mountpoint, binding=None):
    mountpoint = Path(mountpoint)
    top = _entries(mountpoint)
    if set(top) - OS_METADATA - ({binding['generation']} if binding else set()):
        raise CustodyError('unexpected mounted root paths')
    for name in top:
        if not stat.S_ISDIR((mountpoint / name).lstat().st_mode):
            raise CustodyError('mounted top-level type')
    if binding:
        parent = mountpoint
        for key in ('generation', 'task', 'attempt'):
            expected = binding[key]
            if not re.fullmatch('[A-Za-z0-9_-]{1,64}', expected):
                raise CustodyError('inventory binding component')
            if parent != mountpoint and _entries(parent) != [expected]:
                raise CustodyError('unexpected payload subtree')
            parent /= expected
            if parent.is_symlink() or not parent.is_dir():
                raise CustodyError('payload directory type')
            if parent.stat().st_dev != mountpoint.stat().st_dev:
                raise CustodyError('crossed payload directory')
        names = _entries(parent)
        if set(names) != RAW_NAMES:
            raise CustodyError('unexpected raw product paths')
        for name in names:
            if file_identity(mountpoint, parent / name)[0] != mountpoint.stat().st_dev:
                raise CustodyError('crossed raw file')
    return dict(top=top, os_metadata=sorted(set(top) & OS_METADATA), product_binding=binding)


def initialized_state(base):
    base = Path(base)
    root = base / 'state'
    private_directory(root)
    host = base.stat().st_dev
    required = {'io.lock', 'store.lock', 'store.identity', 'store.watermark',
                'store.sqlite3', 'store.sqlite3-wal'}
    names = set(_entries(root, maximum=7))
    if not required <= names or names - required - {'store.sqlite3-shm'}:
        raise CustodyError('unexpected initialized state artifacts')
    for name in names:
        item = root / name
        value = item.lstat()
        if (stat.S_ISLNK(value.st_mode) or value.st_uid != policy.OWNER_UID or value.st_dev != host
                or not stat.S_ISREG(value.st_mode)):
            raise CustodyError('foreign state artifact')
    marker = snapshot(base, root / 'store.identity')['data']
    match = re.fullmatch(b'harflow-storage-2\n9\n([0-9a-f]{32})\n', marker)
    if not match:
        raise CustodyError('initialized marker bytes')
    database = root / 'store.sqlite3'
    db_identity = file_identity(base, database)
    wal = root / 'store.sqlite3-wal'
    try:
        wal_identity = file_identity(base, wal)
    except OSError as exc:
        raise CustodyError('initializer WAL identity') from exc
    if wal_identity[0] != host:
        raise CustodyError('initializer WAL identity')
    connection = sqlite3.connect(database.as_uri() + '?mode=ro', uri=True, timeout=0)
    try:
        connection.execute('PRAGMA query_only=ON')
        connection.execute('BEGIN')
        if (connection.execute('PRAGMA user_version').fetchone() != (9,)
                or connection.execute('PRAGMA application_id').fetchone() != (1212560210,)
                or connection.execute('PRAGMA journal_mode').fetchone() != ('wal',)):
            raise CustodyError('initializer schema/WAL')
        generation = match[1].decode()
        _metadata(connection, generation)
        for table in ('task_headers', 'lifecycle_records', 'lifecycle_acceptance',
                      'lifecycle_intents', 'launch_attempts', 'ownership_records',
                      'task_facts', 'task_processes', 'task_prompts',
                      'artifact_manifests', 'artifact_items', 'capture_records', 'capture_events'):
            if connection.execute('SELECT 1 FROM ' + table + ' LIMIT 1').fetchone():
                raise CustodyError('initializer nonempty catalog')
    finally:
        connection.close()
    if db_identity != file_identity(base, database) or db_identity[0] != host:
        raise CustodyError('initializer DB identity')
    if file_identity(base, wal) != wal_identity:
        raise CustodyError('initializer WAL identity')
    return dict(generation=generation, database_identity=db_identity,
                wal_identity=wal_identity, root=identity(root), shared_memory_rebuild_possible=True)


def layout_checkpoint(base, layout):
    base = Path(base)
    if (not isinstance(layout, dict) or set(layout) != {'version', 'root', 'database', 'payload'}
            or layout['version'] != 1
            or identity(base / 'state') != layout['root']
            or file_identity(base, base / 'state' / 'store.sqlite3') != tuple(layout['database'])
            or private_directory(base / 'state' / 'private-payload') != layout['payload']
            or layout['payload']['device'] == layout['root']['device']
            or layout['database'][0] != base.stat().st_dev
            or layout['root']['device'] != base.stat().st_dev):
        raise CustodyError('mounted layout identity differs')
