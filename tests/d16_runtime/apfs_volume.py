"""Restoration-only bounded capacity and directory-relative inode checks."""
import os
from pathlib import Path
import stat
from .mounted_layout import OS_METADATA
from . import policy
from .policy import CustodyError

MIB = 1024 ** 2
IMAGE = 1024 * MIB
RESERVE = 32 * MIB
CHUNK = MIB
FINE_CHUNK = 768 * 1024
SWITCH = 32 * MIB
RESERVE_REQUESTS = 32
FILLER_REQUESTS = 992
MAX_REQUESTS = RESERVE_REQUESTS + FILLER_REQUESTS
MAX_REQUESTED_BYTES = IMAGE
LOW = 8 * MIB
GAIN = 16 * MIB
RECOVERED = 512 * MIB
HOST_ADMISSION = 2 * IMAGE
HOST_FLOOR = IMAGE
NAMESPACE = 'restoration-files'
NAMES = ('reserve', 'filler')


def capacity_value(value, *, maximum=None):
    """Reject unknown units and inconsistent raw statvfs observations."""
    fields = (value.f_frsize, value.f_blocks, value.f_bavail)
    if (any(type(x) is not int for x in fields) or value.f_frsize <= 0
            or value.f_blocks <= 0 or not 0 <= value.f_bavail <= value.f_blocks):
        raise CustodyError('unknown raw capacity')
    result = dict(block_size=value.f_frsize, available=value.f_bavail * value.f_frsize,
                  total=value.f_blocks * value.f_frsize)
    if maximum is not None and result['total'] > maximum:
        raise CustodyError('raw volume exceeds image bound')
    return result


def capacity_fd(fd):
    return capacity_value(os.fstatvfs(fd), maximum=IMAGE)


def capacity_host(fd, expected, *, floor=HOST_FLOOR, journal=None):
    opened = os.fstat(fd)
    raw = os.fstatvfs(fd)
    if journal is not None:
        journal('host-capacity-observed', block_size=raw.f_frsize, blocks=raw.f_blocks,
                available_blocks=raw.f_bavail, device=opened.st_dev, inode=opened.st_ino,
                expected=expected, floor=floor)
    if (opened.st_dev, opened.st_ino) != (expected['device'], expected['inode']):
        raise CustodyError('host identity drift')
    value = capacity_value(raw)
    if value['available'] < floor:
        raise CustodyError('host capacity floor; preserve')
    return dict(value, device=opened.st_dev, inode=opened.st_ino)


def inode(value, device):
    if (not stat.S_ISREG(value.st_mode) or value.st_uid != policy.OWNER_UID or value.st_dev != device
            or value.st_nlink != 1):
        raise CustodyError('untrusted single-link volume entry')
    return dict(device=value.st_dev, inode=value.st_ino, uid=value.st_uid,
                links=value.st_nlink, size=value.st_size, allocated=value.st_blocks * 512)


def entry(fd, name, device, expected=None, *, complete=False):
    if name not in NAMES:
        raise CustodyError('unregistered entry name')
    value = inode(os.stat(name, dir_fd=fd, follow_symlinks=False), device)
    if expected and any(value[k] != expected[k] for k in ('device', 'inode', 'uid', 'links')):
        raise CustodyError('registered entry identity changed')
    if complete and (not expected or any(value[k] != expected[k] for k in ('size', 'allocated'))):
        raise CustodyError('registered allocation changed')
    return value


def descriptor_entry(fd, namespace_fd, name, device, expected, size):
    """Bookend one held regular descriptor against its no-follow name."""
    held = inode(os.fstat(fd), device)
    named = entry(namespace_fd, name, device, expected)
    if held != named or any(held[k] != expected[k] for k in ('device', 'inode', 'uid', 'links')):
        raise CustodyError('held allocation descriptor differs from registered entry')
    if held['size'] != size:
        raise CustodyError('allocation size evidence differs')
    return held


def create(fd, name, device, *, guard=None):
    if name not in NAMES:
        raise CustodyError('unregistered entry creation')
    if guard is not None:
        guard()
    opened = os.open(name, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW,
                     0o600, dir_fd=fd)
    try:
        value = inode(os.fstat(opened), device)
        entry(fd, name, device, value)
    except Exception:
        os.close(opened)
        raise
    return opened, value


def absent(fd, name):
    try:
        os.stat(name, dir_fd=fd, follow_symlinks=False)
    except FileNotFoundError:
        return True
    raise CustodyError('registered entry remains')


def directory(fd, expected):
    value = os.fstat(fd)
    if (not stat.S_ISDIR(value.st_mode) or value.st_uid != policy.OWNER_UID
            or stat.S_IMODE(value.st_mode) != 0o700
            or (value.st_dev, value.st_ino) != (expected['device'], expected['inode'])):
        raise CustodyError('volume directory identity differs')


def inventory(fd, *, namespace=False):
    allowed = set(NAMES) if namespace else OS_METADATA | {NAMESPACE}
    names = []
    with os.scandir(fd) as iterator:
        for item in iterator:
            if len(names) >= len(allowed):
                raise CustodyError('restoration inventory bound')
            names.append(item.name)
    if len(names) > len(allowed) or set(names) - allowed:
        raise CustodyError('unexpected restoration paths')
    for name in names:
        value = os.stat(name, dir_fd=fd, follow_symlinks=False)
        if namespace:
            inode(value, os.fstat(fd).st_dev)
        elif not stat.S_ISDIR(value.st_mode) or value.st_dev != os.fstat(fd).st_dev:
            raise CustodyError('unexpected restoration metadata type/device')
    return dict(names=sorted(names), os_metadata=sorted(set(names) & OS_METADATA))


def open_namespace(mount_fd, mount_identity, *, guard=None):
    directory(mount_fd, mount_identity)
    inventory(mount_fd)
    if guard is not None:
        guard()
    os.mkdir(NAMESPACE, 0o700, dir_fd=mount_fd)
    fd = os.open(NAMESPACE, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=mount_fd)
    try:
        value = os.fstat(fd)
        expected = dict(device=value.st_dev, inode=value.st_ino)
        directory(fd, expected)
        listed = os.stat(NAMESPACE, dir_fd=mount_fd, follow_symlinks=False)
        if (listed.st_dev, listed.st_ino) != (value.st_dev, value.st_ino):
            raise CustodyError('namespace entry changed')
        if value.st_dev != mount_identity['device'] or inventory(fd, namespace=True)['names']:
            raise CustodyError('namespace volume/freshness differs')
        return fd, expected
    except Exception:
        os.close(fd)
        raise


def namespace_checkpoint(mount_fd, fd, mount_identity, expected):
    directory(mount_fd, mount_identity)
    directory(fd, expected)
    listed = os.stat(NAMESPACE, dir_fd=mount_fd, follow_symlinks=False)
    if (listed.st_dev, listed.st_ino) != (expected['device'], expected['inode']):
        raise CustodyError('namespace mapping changed')
    return inventory(mount_fd), inventory(fd, namespace=True)
