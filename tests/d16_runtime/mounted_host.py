"""Fixed healthy image lifecycle and scoped host metadata checks."""
import hashlib
import os
from pathlib import Path
import plistlib
import re
import stat
from .mounted_layout import capacity, inventory, validate_mapping, validate_volume
from .mounted_packet import identity, private_directory
from . import policy
from .policy import CustodyError


def inspect_acl(path):
    """Bounded read-only static probe; creates no evidence or case files."""
    from .mounted_commands import HostCommands
    host = HostCommands(None, {'PATH': '/usr/bin:/bin', 'LC_ALL': 'C'})
    try:
        acl_clean(host, path)
        return host.events
    finally:
        host.close()


def acl_clean(host, path):
    result = host.run(['/bin/ls', '-lde', str(path)], 8)
    lines = result['stdout'].decode().splitlines()
    if (len(lines) != 1 or not lines[0].split() or '+' in lines[0].split()[0]
            or re.search(r'^\s*\d+:', result['stdout'].decode(), re.M)):
        raise CustodyError('extended ACL or unknown ACL inspection; preserve')
    host.journal('acl', path=str(path), inspection=result['stdout'].decode())


def info(host):
    return plistlib.loads(host.run(['/usr/bin/hdiutil', 'info', '-plist'], 10)['stdout'])


def unused(host, backing, mount):
    rows = info(host).get('images')
    if not isinstance(rows, list) or any(not isinstance(row, dict) or not isinstance(
            row.get('system-entities'), list) for row in rows):
        raise CustodyError('image inventory unknown')
    if any(row.get('image-path') == str(backing) or any(
            e.get('mount-point') == str(mount) for e in row.get('system-entities', [])) for row in rows):
        raise CustodyError('backing/mount already attached')


def attest(host, base, expected=None):
    base = Path(base)
    backing, mount = base / 'healthy.dmg', base / 'state' / 'private-payload'
    mapping = info(host)
    device = validate_mapping(mapping, backing, mount)
    disk = plistlib.loads(host.run(['/usr/sbin/diskutil', 'info', '-plist', device], 10)['stdout'])
    result = dict(device=device, volume_uuid=validate_volume(disk, device, mount),
                  backing=backing_identity(backing, base), payload=private_directory(mount), capacity=capacity(mount))
    if result['payload']['device'] == base.stat().st_dev:
        raise CustodyError('image remains on host device')
    if expected and any(result[key] != expected[key] for key in ('device', 'volume_uuid', 'backing', 'payload')):
        raise CustodyError('image identity changed; preserve')
    host.journal('image-attestation', **result)
    return result


def backing_identity(backing, base):
    value = Path(backing).lstat()
    if (not stat.S_ISREG(value.st_mode) or value.st_uid != policy.OWNER_UID or value.st_nlink != 1
            or value.st_dev != Path(base).stat().st_dev or not 0 < value.st_size <= 1024 ** 3 + 16 * 1024 ** 2):
        raise CustodyError('backing file type/owner/device/size')
    return identity(backing)


def _private_mounted(host, base, backing, mount, original):
    device = validate_mapping(info(host), backing, mount)
    disk = plistlib.loads(host.run(['/usr/sbin/diskutil', 'info', '-plist', device], 10)['stdout'])
    validate_volume(disk, device, mount)
    value = mount.lstat()
    if (mount.resolve(strict=True) != mount or not stat.S_ISDIR(value.st_mode)
            or value.st_uid != policy.OWNER_UID or value.st_dev == base.stat().st_dev
            or backing_identity(backing, base) != original):
        raise CustodyError('untrusted mounted directory; preserve')
    descriptor = os.open(mount, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        opened = os.fstat(descriptor)
        if (opened.st_dev, opened.st_ino) != (value.st_dev, value.st_ino):
            raise CustodyError('mounted directory changed')
        os.fchmod(descriptor, 0o700)
    finally:
        os.close(descriptor)


def create_mount(host, base):
    base = Path(base)
    backing, mount = base / 'healthy.dmg', base / 'state' / 'private-payload'
    if backing.exists() or backing.is_symlink() or list(mount.iterdir()):
        raise CustodyError('backing/mount not fresh')
    host.info_scope = (str(backing), str(mount))
    unused(host, backing, mount)
    underlying = private_directory(mount)
    value = os.statvfs(base)
    available, required = value.f_bavail * value.f_frsize, 2 * 1024 ** 3
    host.journal('host-capacity-preflight', path=str(base), device=base.stat().st_dev,
                 available_bytes=available, required_bytes=required,
                 image_bytes=1024 ** 3, headroom_bytes=1024 ** 3, admitted=available >= required)
    if available < required:
        raise CustodyError('host capacity below image plus headroom')
    host.run(['/usr/bin/hdiutil', 'create', '-size', '1g', '-fs', 'APFS',
              '-volname', 'D16-healthy', '-type', 'UDIF', str(backing)], 30)
    original = backing_identity(backing, base)
    unused(host, backing, mount)
    reply = plistlib.loads(host.run(['/usr/bin/hdiutil', 'attach', '-plist', '-nobrowse',
              '-owners', 'on', '-mountpoint', str(mount), str(backing)], 30)['stdout'])
    attached = dict(images=[dict(reply, **{'image-path': str(backing)})])
    validate_mapping(attached, backing, mount)
    _private_mounted(host, base, backing, mount, original)
    acl_clean(host, mount)
    value = attest(host, base)
    if value['backing'] != original:
        raise CustodyError('backing identity changed during attach')
    host.journal('initial-inventory', **inventory(mount))
    return underlying, value


def detach(host, base, underlying, expected):
    base = Path(base)
    mount = base / 'state' / 'private-payload'
    attest(host, base, expected)
    host.run(['/usr/bin/hdiutil', 'detach', expected['device']], 30)
    unused(host, base / 'healthy.dmg', mount)
    if private_directory(mount) != underlying or list(mount.iterdir()):
        raise CustodyError('detached underlying directory changed')
    if identity(base / 'healthy.dmg') != expected['backing']:
        raise CustodyError('detached backing changed')
    host.journal('normal-detach-verified', underlying=underlying, backing=expected['backing'])
