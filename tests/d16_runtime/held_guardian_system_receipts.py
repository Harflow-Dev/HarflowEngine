"""Exclusive descriptor-relative evidence for the private guardian child."""
import base64
import hashlib
import json
import math
import os
import stat
from types import MappingProxyType
from .policy import CustodyError


def value(item):
    if item is None or type(item) in (bool, int, str):
        return item
    if type(item) is float and math.isfinite(item):
        return item
    if type(item) is bytes:
        return {'$bytes': base64.b64encode(item).decode('ascii')}
    if type(item) in (tuple, list):
        return [value(x) for x in item]
    if type(item) in (dict, MappingProxyType):
        if item and all(type(k) is int for k in item):
            return {'$intmap': [[k, value(item[k])] for k in sorted(item)]}
        if all(type(k) is str and k not in ('$bytes', '$intmap') for k in item):
            return {k: value(v) for k, v in item.items()}
    raise CustodyError('unsupported receipt value')


def encode(item):
    return json.dumps(value(item), sort_keys=True, separators=(',', ':'),
                      ensure_ascii=True, allow_nan=False).encode('ascii') + b'\n'


def identity(info):
    return info.st_dev, info.st_ino, info.st_uid, info.st_mode


class ReceiptStore:
    def __init__(self, case_path, recorder_path, case_identity, recorder_identity,
                 *, os_api=os, clock):
        self.os, self.clock = os_api, clock
        self.paths = {'case': case_path, 'recorder': recorder_path}
        self.pins = {'case': case_identity, 'recorder': recorder_identity}
        self.handles = {}
        self.events = self.total = 0
        self.complete = True
        self.journal = None

    def admit(self):
        if self.handles:
            raise CustodyError('receipt store already admitted')
        for key in self.paths:
            self.handles[key] = self._open(key)

    def _open(self, key):
        fd = self.os.open(self.paths[key], self.os.O_RDONLY | self.os.O_DIRECTORY | self.os.O_NOFOLLOW)
        info = self.os.fstat(fd)
        if (identity(info) != self.pins[key] or not stat.S_ISDIR(info.st_mode)
                or info.st_uid != 503 or stat.S_IMODE(info.st_mode) != 0o700):
            self.os.close(fd)
            raise CustodyError('receipt directory pin')
        return fd

    def check(self, key):
        if (identity(self.os.fstat(self.handles[key])) != self.pins[key]
                or identity(self.os.stat(self.paths[key], follow_symlinks=False)) != self.pins[key]):
            raise CustodyError('receipt directory changed')

    def _within(self, deadline):
        if self.clock() >= deadline:
            raise CustodyError('receipt deadline')

    def _new(self, key, name):
        self.check(key)
        fd = self.os.open(name, self.os.O_WRONLY | self.os.O_CREAT | self.os.O_EXCL |
                          self.os.O_NOFOLLOW, 0o600, dir_fd=self.handles[key])
        self.os.fchmod(fd, 0o600)
        return fd

    def _write(self, fd, data, deadline):
        remaining = data
        while remaining:
            self._within(deadline)
            n = self.os.write(fd, remaining)
            if type(n) is not int or not 0 < n <= len(remaining):
                raise CustodyError('receipt short write')
            remaining = remaining[n:]
        self.os.fsync(fd)
        self._within(deadline)

    def exclusive(self, key, name, data, deadline, cap):
        if type(data) is not bytes or len(data) > cap:
            raise CustodyError('receipt size')
        self._within(deadline)
        fd = self._new(key, name)
        try:
            self._write(fd, data, deadline)
            self.os.fsync(self.handles[key])
            self.check(key)
            self._within(deadline)
        finally:
            self.os.close(fd)
        return hashlib.sha256(data).hexdigest()

    def record(self, kind, payload, deadline):
        if not self.complete:
            raise CustodyError('journal permanently incomplete')
        try:
            data = encode(dict(sequence=self.events, kind=kind, payload=payload,
                               at_ns=int(self.clock() * 1e9)))
            if self.events >= 2048 or len(data) > 1048576 or self.total + len(data) > 33554432:
                raise CustodyError('journal bound')
            self._within(deadline)
            if self.journal is None:
                self.journal = self._new('recorder', 'guardian-events.jsonl')
            self.events += 1
            self.total += len(data)
            self._write(self.journal, data, deadline)
            self.os.fsync(self.handles['recorder'])
            self.check('recorder')
        except BaseException:
            self.complete = False
            raise
