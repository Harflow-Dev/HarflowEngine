"""Inert exact packet validation and exclusive mounted-case reservation."""
import hashlib
import json
import os
from pathlib import Path
import platform
import pwd
import re
import stat
import sys
from .case import pin
from . import policy
from .policy import CustodyError

FIELDS = {'version', 'uid', 'platform', 'machine', 'python', 'parent', 'case',
          'subject_source_commit', 'harness_source_commit', 'source_manifest', 'pins', 'policy'}


def identity(path):
    path = Path(path)
    if not path.is_absolute() or path.resolve(strict=True) != path:
        raise CustodyError('noncanonical path')
    value = path.lstat()
    return dict(device=value.st_dev, inode=value.st_ino)


def private_directory(path):
    value = Path(path).lstat()
    if (not stat.S_ISDIR(value.st_mode) or value.st_uid != policy.OWNER_UID
            or stat.S_IMODE(value.st_mode) != 0o700):
        raise CustodyError('private UID 503 directory required')
    return identity(path)


def validate_packet(value, *, acl_check=None):
    if not isinstance(value, dict) or set(value) != FIELDS:
        raise CustodyError('packet fields')
    if (value['version'] != 1 or value['uid'] != 503 or value['platform'] != 'Darwin'
            or value['machine'] != 'arm64' or value['policy'] != 'healthy-no-fill-v1'):
        raise CustodyError('packet policy')
    if (os.getuid() != 503 or platform.system() != 'Darwin' or platform.machine() != 'arm64'):
        raise CustodyError('host platform/UID differs')
    if any(not re.fullmatch('[0-9a-f]{40}', value[k]) for k in ('subject_source_commit', 'harness_source_commit')):
        raise CustodyError('source revision')
    parent = value['parent']
    if set(parent) != {'path', 'device', 'inode'}:
        raise CustodyError('parent pin fields')
    path, case = Path(parent['path']), Path(value['case'])
    if path.parent != Path(pwd.getpwuid(503).pw_dir) or private_directory(path) != {k: parent[k] for k in ('device', 'inode')}:
        raise CustodyError('parent identity/home scope')
    if (case.parent != path or not re.fullmatch('case-[a-zA-Z0-9_-]{1,24}', case.name)
            or len(os.fsencode(case / 'control.sock')) > 100 or case.exists() or case.is_symlink()):
        raise CustodyError('case path must be fresh exact direct child')
    _pins(value)
    if acl_check is None:
        from .mounted_host import inspect_acl
        acl_check = inspect_acl
    acl_check(path)
    return value


def _pins(value):
    python = value['python']
    if set(python) != {'path', 'sha256', 'version'} or python['version'] != '3.13.5':
        raise CustodyError('Python pin fields/version')
    if tuple(sys.version_info[:3]) != (3, 13, 5):
        raise CustodyError('running Python version differs')
    if pin(python['path'], python['sha256']) != Path(sys.executable).resolve(strict=True):
        raise CustodyError('running Python path differs')
    if set(value['pins']) != {'ctl', 'observer', 'initializer', 'fake'}:
        raise CustodyError('component pin names')
    for name, item in value['pins'].items():
        if set(item) != {'path', 'sha256', 'source_commit'} or not re.fullmatch('[0-9a-f]{40}', item['source_commit']):
            raise CustodyError('component provenance fields')
        if name != 'fake':
            pin(item['path'], item['sha256'])
    source = Path(__file__).parent
    manifest = {p.name: hashlib.sha256(p.read_bytes()).hexdigest() for p in source.glob('*.py')}
    if value['source_manifest'] != manifest:
        raise CustodyError('harness source manifest differs')
    fake = source / 'fake_agent.py'
    if (not stat.S_ISREG(fake.lstat().st_mode)
            or Path(value['pins']['fake']['path']) != fake.resolve()
            or value['pins']['fake']['sha256'] != manifest['fake_agent.py']):
        raise CustodyError('fake source differs')


def load_packet(path, execute_sha256=None, *, return_bytes=False):
    path = Path(path)
    if path.is_symlink() or not path.is_file() or path.stat().st_size > 65536:
        raise CustodyError('packet type/size')
    data = path.read_bytes()
    if execute_sha256 is not None and (not re.fullmatch('[0-9a-f]{64}', execute_sha256)
                                       or hashlib.sha256(data).hexdigest() != execute_sha256):
        raise CustodyError('execute packet SHA differs')
    def unique(pairs):
        result = {}
        for key, item in pairs:
            if key in result:
                raise CustodyError('duplicate packet field')
            result[key] = item
        return result
    value = validate_packet(json.loads(data, object_pairs_hook=unique))
    return (value, data) if return_bytes else value


def reserve_case(packet, *, acl_check=None):
    validate_packet(packet, acl_check=acl_check)
    case = Path(packet['case'])
    case.mkdir(mode=0o700)
    private_directory(case)
    descriptor = os.open(case.parent, os.O_RDONLY | os.O_DIRECTORY)
    try:
        os.fsync(descriptor)
    finally:
        os.close(descriptor)
    return case
