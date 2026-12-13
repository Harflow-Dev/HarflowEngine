"""Inert, closed APFS restoration packet checks; no image launcher import."""
import hashlib
import os
from pathlib import Path
import platform
import pwd
import re
import sys
import stat
from . import apfs_volume as volume
from .case import pin
from .mounted_packet import private_directory
from . import policy
from .policy import CustodyError
from .protocol import finite_json
from .recovery_packet import PYTHON_PINS, STUB, source_manifest

CONSTANTS = dict(pressure_admission='exact-filler-write-enospc', image_bytes=volume.IMAGE, reserve_bytes=volume.RESERVE,
                 chunk_bytes=volume.CHUNK, fine_chunk_bytes=volume.FINE_CHUNK,
                 switch_bytes=volume.SWITCH, reserve_requests=volume.RESERVE_REQUESTS,
                 filler_requests=volume.FILLER_REQUESTS, max_requests=volume.MAX_REQUESTS,
                 max_requested_bytes=volume.MAX_REQUESTED_BYTES,
                 low_bytes=volume.LOW, reserve_gain_bytes=volume.GAIN,
                 restored_bytes=volume.RECOVERED, host_admission_bytes=volume.HOST_ADMISSION,
                 host_floor_bytes=volume.HOST_FLOOR, setup_seconds=240, pressure_seconds=90,
                 restoration_seconds=30, settlement_seconds=220, overall_seconds=600)
FIELDS = {'version', 'policy', 'uid', 'platform', 'machine', 'parent', 'case',
          'python', 'source_manifest', 'source_commit', 'constants'}


def validate_packet(value, *, acl_check=None, reserved=False):
    if type(value) is not dict or set(value) != FIELDS:
        raise CustodyError('APFS packet fields')
    if (type(value['version']) is not int or value['version'] != 3
            or value['policy'] != 'apfs-restoration-no-engine-v3'
            or type(value['uid']) is not int or value['uid'] != 503
            or value['platform'] != 'Darwin' or value['machine'] != 'arm64'
            or value['constants'] != CONSTANTS):
        raise CustodyError('APFS packet policy/constants')
    if (os.getuid() != 503 or platform.system() != 'Darwin' or platform.machine() != 'arm64'
            or tuple(sys.version_info[:3]) != (3, 13, 5)):
        raise CustodyError('APFS host platform/UID differs')
    if value['python'] != PYTHON_PINS or Path(sys.executable).resolve() != Path(STUB):
        raise CustodyError('APFS Python pins differ')
    for item in PYTHON_PINS.values():
        pin(item['path'], item['sha256'])
    if not isinstance(value['source_commit'], str) or not re.fullmatch('[0-9a-f]{40}', value['source_commit']):
        raise CustodyError('APFS source commit')
    if value['source_manifest'] != source_manifest():
        raise CustodyError('APFS harness source manifest differs')
    parent = value['parent']
    if type(parent) is not dict or set(parent) != {'path', 'device', 'inode'}:
        raise CustodyError('APFS parent fields')
    path, case = Path(parent['path']), Path(value['case'])
    if (path.parent != Path(pwd.getpwuid(503).pw_dir)
            or private_directory(path) != {k: parent[k] for k in ('device', 'inode')}):
        raise CustodyError('APFS parent home/identity differs')
    if (case.parent != path or not re.fullmatch('apfs-[A-Za-z0-9_-]{1,24}', case.name)
            or any(c.isspace() for c in str(case)) or case.is_symlink()
            or (case.exists() if not reserved else not case.exists())):
        raise CustodyError('APFS case must be absent direct child')
    if reserved:
        private_directory(case)
    if acl_check is None:
        from .mounted_host import inspect_acl
        acl_check = inspect_acl
    acl_check(path)
    return value


def read_bound(path, cap):
    fd = None
    try:
        fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
        before = os.fstat(fd)
        if (not stat.S_ISREG(before.st_mode) or before.st_uid != policy.OWNER_UID
                or before.st_nlink != 1 or not 0 < before.st_size <= cap):
            raise CustodyError('bounded input type/owner/links/size')
        chunks, size = [], 0
        while size <= cap:
            data = os.read(fd, min(65536, cap + 1 - size))
            if not data:
                break
            chunks.append(data)
            size += len(data)
        after = os.fstat(fd)
        keys = ('st_dev', 'st_ino', 'st_mode', 'st_uid', 'st_nlink', 'st_size', 'st_mtime_ns', 'st_ctime_ns')
        if (size > cap or any(getattr(before, k) != getattr(after, k) for k in keys)
                or size != before.st_size):
            raise CustodyError('bounded input changed/cap')
        return b''.join(chunks)
    except OSError as exc:
        raise CustodyError('bounded input open/read/stat failed: ' + str(exc)) from exc
    finally:
        if fd is not None:
            try:
                os.close(fd)
            except OSError as exc:
                raise CustodyError('bounded input close failed: ' + str(exc)) from exc


def load_packet(path, execute_sha256=None, *, return_bytes=False):
    data = read_bound(path, 65536)
    if execute_sha256 is not None and (not isinstance(execute_sha256, str)
            or not re.fullmatch('[0-9a-f]{64}', execute_sha256)
            or hashlib.sha256(data).hexdigest() != execute_sha256):
        raise CustodyError('APFS exact packet SHA differs')
    value = validate_packet(finite_json(data, cap=65536))
    return (value, data) if return_bytes else value


def reserve_case(packet, *, acl_check=None):
    validate_packet(packet, acl_check=acl_check)
    base = Path(packet['case'])
    base.mkdir(mode=0o700)
    private_directory(base)
    fd = os.open(base.parent, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)
    return base
