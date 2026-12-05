"""Descriptor-relative preparation of a private, inert held-writer case."""
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import stat

from .held_case_spec import pin, load_healthy_spec
from .policy import CustodyError


_DIGEST = re.compile(r'[0-9a-f]{64}\Z')
_NAME = re.compile(r'(?:[a-z][a-z0-9_]{0,119}|__init__)\.py\Z')
_DIRECTORY = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW


def _sources(source_bytes, source_hashes):
    if (type(source_bytes) is not dict or type(source_hashes) is not dict
            or not 1 <= len(source_bytes) <= 64
            or source_bytes.keys() != source_hashes.keys()
            or 'fake_agent.py' not in source_bytes):
        raise CustodyError('source manifest keys')
    total = 0
    for name, data in source_bytes.items():
        digest = source_hashes[name]
        if (type(name) is not str or not _NAME.fullmatch(name)
                or type(data) is not bytes or len(data) > 131072
                or type(digest) is not str or not _DIGEST.fullmatch(digest)
                or hashlib.sha256(data).hexdigest() != digest):
            raise CustodyError('source manifest bytes/digest')
        total += len(data)
    if total > 4194304:
        raise CustodyError('source manifest total')
    return dict(source_hashes)


def _identity(info):
    return (info.st_dev, info.st_ino, info.st_uid, info.st_mode)


def _check_directory(fd, uid, expected=None):
    info = os.fstat(fd)
    if (not stat.S_ISDIR(info.st_mode) or info.st_uid != uid
            or stat.S_IMODE(info.st_mode) != 0o700
            or (expected is not None and (info.st_dev, info.st_ino) != expected)):
        raise CustodyError('directory identity/permissions')
    return _identity(info)


def _write(parent, name, data, mode):
    fd = os.open(name, os.O_RDWR | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW,
                 mode, dir_fd=parent)
    try:
        os.fchmod(fd, mode)
        view = memoryview(data)
        while view:
            count = os.write(fd, view)
            if count <= 0:
                raise CustodyError('short case write')
            view = view[count:]
        os.fsync(fd)
        return fd
    except BaseException:
        os.close(fd)
        raise


def _bookends(base, records):
    for relative, identity in records.items():
        target = base if relative == '.' else base / relative
        if target.resolve() != target or _identity(target.lstat()) != identity:
            raise CustodyError('case path identity changed')


def _fake_digest(fd, expected_size):
    if os.fstat(fd).st_size != expected_size:
        raise CustodyError('fake size changed')
    os.lseek(fd, 0, os.SEEK_SET)
    digest = hashlib.sha256()
    remaining = expected_size
    while remaining:
        data = os.read(fd, min(65536, remaining))
        if not data:
            raise CustodyError('fake truncated')
        digest.update(data)
        remaining -= len(data)
    if os.read(fd, 1) or os.fstat(fd).st_size != expected_size:
        raise CustodyError('fake size changed')
    return digest.hexdigest()


def prepare_held_case(base, *, parent_device, parent_inode, uid, ctl,
                      ctl_sha256, observer, observer_sha256, subject_commit,
                      source_bytes, source_hashes):
    """Prepare only files; preserve every partial object on failure."""
    base = Path(base)
    if (not base.is_absolute() or base.resolve() != base
            or any(c.isspace() for c in str(base))
            or type(uid) is not int or uid != os.getuid()
            or type(parent_device) is not int or parent_device < 0
            or type(parent_inode) is not int or parent_inode <= 0
            or type(subject_commit) is not str
            or re.fullmatch(r'[0-9a-f]{40}', subject_commit) is None
            or len(os.fsencode(base / 'control.sock')) > 100):
        raise CustodyError('case input/path')
    hashes = _sources(source_bytes, source_hashes)
    for digest in (ctl_sha256, observer_sha256):
        if type(digest) is not str or not _DIGEST.fullmatch(digest):
            raise CustodyError('executable digest')
    ctl = pin(ctl, ctl_sha256)
    observer = pin(observer, observer_sha256)
    spec = dict(mode='output-control', nonce=secrets.token_hex(16), ctl=str(ctl),
                ctl_sha256=ctl_sha256, observer=str(observer),
                observer_sha256=observer_sha256, subject_source_commit=subject_commit,
                fake_sha256=hashes['fake_agent.py'], custody_source_sha256=hashes)
    encoded = (json.dumps(spec, sort_keys=True) + '\n').encode()
    if len(encoded) > 16384:
        raise CustodyError('spec size')
    return _prepare(base, uid, (parent_device, parent_inode), spec, encoded,
                    source_bytes['fake_agent.py'])


def _prepare(base, uid, parent_identity, spec, encoded, fake):
    handles = []
    try:
        parent = os.open(base.parent, _DIRECTORY)
        handles.append(parent)
        parent_pin = _check_directory(parent, uid, parent_identity)
        root = os.open(base.name, _DIRECTORY, dir_fd=parent)
        handles.append(root)
        records = {'.': _check_directory(root, uid)}
        if os.listdir(root):
            raise CustodyError('case must be empty')
        if _identity(base.parent.lstat()) != parent_pin or base.parent.resolve() != base.parent:
            raise CustodyError('parent path changed')
        _bookends(base, records)
        for name in ('bin', 'home', 'tmp', 'repo'):
            os.mkdir(name, 0o700, dir_fd=root)
            fd = os.open(name, _DIRECTORY, dir_fd=root)
            handles.append(fd)
            os.fchmod(fd, 0o700)
            records[name] = _check_directory(fd, uid)
            if name == 'bin':
                bin_fd = fd
        fake_fd = _write(bin_fd, 'claude', fake, 0o700)
        handles.append(fake_fd)
        records['bin/claude'] = _identity(os.fstat(fake_fd))
        marker = _write(root, '.d16-case', spec['nonce'].encode(), 0o600)
        handles.append(marker)
        records['.d16-case'] = _identity(os.fstat(marker))
        spec_fd = _write(root, 'spec.json', encoded, 0o600)
        handles.append(spec_fd)
        records['spec.json'] = _identity(os.fstat(spec_fd))
        os.fsync(bin_fd)
        os.fsync(root)
        _verify(base, parent_pin, records, spec, fake_fd, len(fake))
        return base, base / 'spec.json'
    finally:
        for fd in reversed(handles):
            os.close(fd)


def _verify(base, parent_pin, records, spec, fake_fd, fake_size):
    _bookends(base, records)
    if _identity(base.parent.lstat()) != parent_pin or base.parent.resolve() != base.parent:
        raise CustodyError('parent path changed')
    if _fake_digest(fake_fd, fake_size) != spec['fake_sha256']:
        raise CustodyError('prepared fake differs')
    loaded = load_healthy_spec(base / 'spec.json')
    expected = dict(spec, base=base, ctl=Path(spec['ctl']),
                    observer=Path(spec['observer']), fake=base / 'bin' / 'claude')
    # Whole-spec equality includes the exact supplied source manifest.
    if (loaded != expected
            or _fake_digest(fake_fd, fake_size) != spec['fake_sha256']):
        raise CustodyError('prepared case differs')
    _bookends(base, records)
    if _identity(base.parent.lstat()) != parent_pin or base.parent.resolve() != base.parent:
        raise CustodyError('parent path changed')
    if set(os.listdir(base)) != {'bin', 'home', 'tmp', 'repo', '.d16-case', 'spec.json'}:
        raise CustodyError('unexpected case object')
    if os.listdir(base / 'bin') != ['claude'] or any(os.listdir(base / n) for n in ('home', 'tmp', 'repo')):
        raise CustodyError('unexpected case contents')
