"""Injected descriptor checks for the private held-writer initializer."""
import os
import stat

from .policy import CustodyError


def require(value, reason):
    if not value:
        raise CustodyError(reason)


def identity(value):
    return (value.st_dev, value.st_ino, value.st_uid, value.st_mode)


def directory(fs, fd, expected=None):
    value = fs.fstat(fd)
    require(stat.S_ISDIR(value.st_mode) and value.st_uid == 503
            and stat.S_IMODE(value.st_mode) == 0o700, 'private directory')
    result = identity(value)
    require(expected is None or result == expected, 'directory identity')
    return result


def stable(value):
    return (*identity(value), value.st_nlink, value.st_size,
            value.st_mtime_ns, value.st_ctime_ns)


def named(fs, parent, name, fd, observations):
    original = fs.fstat(fd)
    current = fs.stat(name, dir_fd=parent, follow_symlinks=False)
    observations.append(dict(parent=parent, name=name, expected=stable(original),
                             observed=stable(current)))
    require(stable(original) == stable(current), 'named original identity')
    return original


def regular(fs, fd, mode):
    value = fs.fstat(fd)
    require(stat.S_ISREG(value.st_mode) and value.st_uid == 503
            and stat.S_IMODE(value.st_mode) == mode and value.st_nlink == 1,
            'private regular file')
    return value


def exact_bytes(fs, parent, name, fd, expected, mode, observations):
    before = regular(fs, fd, mode)
    require(before.st_size == len(expected), 'exact file size')
    fs.lseek(fd, 0, os.SEEK_SET)
    result = b''
    for _ in range(len(expected) + 1):
        chunk = fs.read(fd, len(expected) + 1 - len(result))
        require(type(chunk) is bytes and len(chunk) <= len(expected) + 1 - len(result),
                'bounded original read')
        result += chunk
        if not chunk or len(result) > len(expected):
            break
    after = named(fs, parent, name, fd, observations)
    require(result == expected and stable(before) == stable(after), 'exact original readback')
    return identity(before)


def open_directory(fs, parent, name, handles, observations):
    fd = fs.open(name, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC,
                 dir_fd=parent)
    handles.append(fd)
    pin = directory(fs, fd)
    named(fs, parent, name, fd, observations)
    return fd, pin


def open_file(fs, parent, name, handles):
    fd = fs.open(name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_CLOEXEC,
                 dir_fd=parent)
    handles.append(fd)
    return fd


def layout(fs, root, handles, fake, observations):
    require(set(fs.listdir(root)) == {'bin', 'home', 'tmp', 'repo', '.d16-case', 'spec.json'},
            'exact initialized entries')
    records = []
    for name in ('bin', 'home', 'tmp', 'repo'):
        fd, pin = open_directory(fs, root, name, handles, observations)
        records.append((root, name, fd, pin))
        require(set(fs.listdir(fd)) == ({'claude'} if name == 'bin' else set()),
                'exact initialized directory contents')
        if name == 'bin':
            fake_fd = open_file(fs, fd, 'claude', handles)
            exact_bytes(fs, fd, 'claude', fake_fd, fake, 0o700, observations)
    require(set(fs.listdir(root)) == {'bin', 'home', 'tmp', 'repo', '.d16-case', 'spec.json'},
            'final exact initialized entries')
    for parent, name, fd, pin in records:
        require(set(fs.listdir(fd)) == ({'claude'} if name == 'bin' else set()),
                'final directory contents')
        if name == 'bin':
            exact_bytes(fs, fd, 'claude', fake_fd, fake, 0o700, observations)
    return records
