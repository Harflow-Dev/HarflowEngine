"""Restoration-only image lifecycle; healthy lifecycle remains unchanged."""
import os
from pathlib import Path
import plistlib
import stat
from .apfs_volume import capacity_fd, capacity_host, directory, HOST_ADMISSION, inventory
from .mounted_host import acl_clean, backing_identity, info, unused
from .mounted_layout import validate_mapping, validate_volume
from .mounted_packet import private_directory, identity
from . import policy
from .policy import CustodyError


def paths(base):
    return Path(base) / 'restoration.dmg', Path(base) / 'mount-root' / 'payload'


def attest(host, base, expected=None):
    backing, mount = paths(base)
    device = validate_mapping(info(host), backing, mount)
    disk = plistlib.loads(host.run(['/usr/sbin/diskutil', 'info', '-plist', device], 10)['stdout'])
    result = dict(device=device, volume_uuid=validate_volume(disk, device, mount),
                  backing=backing_identity(backing, base), payload=private_directory(mount))
    if result['payload']['device'] == Path(base).stat().st_dev:
        raise CustodyError('restoration mount remains on host')
    fd = os.open(mount, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        directory(fd, result['payload'])
        result['capacity'] = capacity_fd(fd)
    finally:
        os.close(fd)
    if expected and any(result[k] != expected[k] for k in ('device', 'volume_uuid', 'backing', 'payload')):
        raise CustodyError('restoration mount identity drift')
    host.journal('restoration-attestation', **result)
    return result


def secure_mount(host, base, backing, mount, original):
    device = validate_mapping(info(host), backing, mount)
    disk = plistlib.loads(host.run(['/usr/sbin/diskutil', 'info', '-plist', device], 10)['stdout'])
    validate_volume(disk, device, mount)
    value = mount.lstat()
    if (mount.resolve(strict=True) != mount or not stat.S_ISDIR(value.st_mode)
            or value.st_uid != policy.OWNER_UID or value.st_dev == base.stat().st_dev
            or backing_identity(backing, base) != original):
        raise CustodyError('untrusted restoration mount')
    descriptor = os.open(mount, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        opened = os.fstat(descriptor)
        if (opened.st_dev, opened.st_ino) != (value.st_dev, value.st_ino):
            raise CustodyError('restoration mount changed before mode')
        host.budget.check()
        os.fchmod(descriptor, 0o700)
        host.budget.check()
    finally:
        os.close(descriptor)


def create_mount(host, base):
    base = Path(base)
    backing, mount = paths(base)
    if backing.exists() or backing.is_symlink() or list(mount.iterdir()):
        raise CustodyError('restoration backing/mount not fresh')
    host.info_scope = str(backing), str(mount)
    unused(host, backing, mount)
    underlying = private_directory(mount)
    host_identity = identity(base)
    fd = os.open(base, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        host.journal('host-capacity-preflight', **capacity_host(fd, host_identity, floor=HOST_ADMISSION, journal=host.journal))
    finally:
        os.close(fd)
    host.run(['/usr/bin/hdiutil', 'create', '-size', '1g', '-fs', 'APFS',
              '-volname', 'D16-restoration', '-type', 'UDIF', str(backing)], 30)
    original = backing_identity(backing, base)
    unused(host, backing, mount)
    reply = plistlib.loads(host.run(['/usr/bin/hdiutil', 'attach', '-plist', '-nobrowse',
             '-owners', 'on', '-mountpoint', str(mount), str(backing)], 30)['stdout'])
    validate_mapping(dict(images=[dict(reply, **{'image-path': str(backing)})]), backing, mount)
    secure_mount(host, base, backing, mount, original)
    acl_clean(host, mount)
    mounted = attest(host, base)
    if mounted['backing'] != original or mounted['capacity']['available'] < 512 * 1024 ** 2:
        raise CustodyError('initial backing/capacity differs')
    fd = os.open(mount, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        host.journal('initial-inventory', **inventory(fd))
    finally:
        os.close(fd)
    return underlying, mounted


def detach(host, base, underlying, expected):
    backing, mount = paths(base)
    current = attest(host, base, expected)
    if current['capacity']['available'] < 512 * 1024 ** 2:
        raise CustodyError('restoration final capacity below 512 MiB')
    host.journal('ordinary-detach-intent', device=expected['device'])
    host.budget.check()
    host.run(['/usr/bin/hdiutil', 'detach', expected['device']], 30)
    unused(host, backing, mount)
    if private_directory(mount) != underlying or list(mount.iterdir()):
        raise CustodyError('restoration underlying directory differs')
    if identity(backing) != expected['backing']:
        raise CustodyError('restoration backing changed')
    host.journal('normal-detach-verified', underlying=underlying, backing=expected['backing'])
