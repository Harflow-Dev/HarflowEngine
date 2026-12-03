"""Closed no-image rehearsal packet checks; validation cannot launch roles."""
import hashlib
import os
from pathlib import Path
import platform
import pwd
import re
import sys
from .case import pin
from .mounted_packet import private_directory
from .policy import CustodyError
from .protocol import finite_json

STUB = '/Library/Frameworks/Python.framework/Versions/3.13/bin/python3.13'
EXECUTABLE = '/Library/Frameworks/Python.framework/Versions/3.13/Resources/Python.app/Contents/MacOS/Python'
PYTHON_PINS = {
    'stub': {'path': STUB, 'sha256': '542c879fdc2cfe0be223e4729082bac529780d90c6d811c853de852765b35a35'},
    'executable': {'path': EXECUTABLE, 'sha256': '9c0d775305e3750823c918bf176a443224aab90bf8c243b6edb82d3939f1ca65'},
}
REVIEWED_OBSERVER_SHA256 = '439fc90cb90de0ae18930a3b07bd87d8959e8b45c4bea052bdad26850d1e9fb3'
FIELDS = {'version', 'policy', 'uid', 'platform', 'machine', 'parent', 'case',
          'python', 'observer', 'source_manifest', 'source_commit', 'cases'}


def source_manifest():
    return {p.name: hashlib.sha256(p.read_bytes()).hexdigest()
            for p in Path(__file__).parent.glob('*.py')}


def rehash_interpreters(packet, audit):
    for name, item in PYTHON_PINS.items():
        if packet['python'] != PYTHON_PINS:
            raise CustodyError('installed Python pins differ')
        pin(item['path'], item['sha256'])
        audit.write('installed-python-rehash', component=name, path=item['path'],
                    sha256=item['sha256'], matches=True, atomic=False)


def validate_packet(value, *, acl_check=None):
    if type(value) is not dict or set(value) != FIELDS:
        raise CustodyError('recovery packet fields')
    if (type(value['version']) is not int or value['version'] != 2
            or value['policy'] != 'synthetic-recovery-only-v2'
            or type(value['uid']) is not int or value['uid'] != 503
            or value['platform'] != 'Darwin' or value['machine'] != 'arm64'
            or value['cases'] != ['A', 'B', 'C', 'D']):
        raise CustodyError('recovery packet policy')
    if (os.getuid() != 503 or platform.system() != 'Darwin'
            or platform.machine() != 'arm64' or tuple(sys.version_info[:3]) != (3, 13, 5)):
        raise CustodyError('recovery host differs')
    if value['python'] != PYTHON_PINS or Path(sys.executable).resolve() != Path(STUB):
        raise CustodyError('running Python executable differs')
    if not isinstance(value['source_commit'], str) or not re.fullmatch('[0-9a-f]{40}', value['source_commit']):
        raise CustodyError('source commit')
    parent = value['parent']
    if type(parent) is not dict or set(parent) != {'path', 'device', 'inode'}:
        raise CustodyError('private parent fields')
    path, case = Path(parent['path']), Path(value['case'])
    if (path.parent != Path(pwd.getpwuid(503).pw_dir)
            or private_directory(path) != {k: parent[k] for k in ('device', 'inode')}):
        raise CustodyError('private parent identity differs')
    if (case.parent != path or not re.fullmatch('recovery-[a-zA-Z0-9_-]{1,24}', case.name)
            or any(c.isspace() for c in str(case)) or case.exists() or case.is_symlink()):
        raise CustodyError('exclusive fresh case required')
    if value['source_manifest'] != source_manifest():
        raise CustodyError('recovery source manifest differs')
    observer = value['observer']
    if type(observer) is not dict or set(observer) != {'path', 'sha256'}:
        raise CustodyError('observer pin fields')
    if (REVIEWED_OBSERVER_SHA256 is None
            or observer['sha256'] != REVIEWED_OBSERVER_SHA256):
        raise CustodyError('reviewed observer digest differs')
    pin(observer['path'], observer['sha256'])
    for item in PYTHON_PINS.values():
        pin(item['path'], item['sha256'])
    if acl_check is None:
        from .mounted_host import inspect_acl
        acl_check = inspect_acl
    acl_check(path)
    return value


def load_packet(path, execute_sha256=None, *, return_bytes=False):
    path = Path(path)
    if path.is_symlink() or not path.is_file() or path.stat().st_size > 65536:
        raise CustodyError('recovery packet file')
    data = path.read_bytes()
    if execute_sha256 is not None and (not isinstance(execute_sha256, str)
            or not re.fullmatch('[0-9a-f]{64}', execute_sha256)
            or hashlib.sha256(data).hexdigest() != execute_sha256):
        raise CustodyError('exact recovery packet digest differs')
    packet = validate_packet(finite_json(data, cap=65536))
    return (packet, data) if return_bytes else packet


def reserve_case(packet, *, acl_check=None):
    validate_packet(packet, acl_check=acl_check)
    path = Path(packet['case'])
    path.mkdir(mode=0o700)
    private_directory(path)
    if acl_check is None:
        from .mounted_host import inspect_acl
        acl_check = inspect_acl
    acl_check(path)
    descriptor = os.open(path.parent, os.O_RDONLY | os.O_DIRECTORY)
    try:
        os.fsync(descriptor)
    finally:
        os.close(descriptor)
    return path
