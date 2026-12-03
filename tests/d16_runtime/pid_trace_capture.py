"""Exclusive bounded evidence files beneath an already reserved private case.

Construction creates evidence files, never a case or claim. The caller retains
this object until original process custody is settled; close is not cleanup.
"""
import hashlib
import json
import os
import re
import stat
from .pid_trace_host import Refusal


class Capture:
    def __init__(self, case, *, uid=503):
        self.case, self.uid, self.streams = case, uid, {}
        self.journal_bytes, self.journal_records = 0, 0
        self.failed, self.closed = False, False
        self.journal_hash = hashlib.sha256()
        if os.path.realpath(case) != case:
            raise Refusal('capture_noncanonical_case')
        self.directory = os.open(case, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
        root = os.fstat(self.directory)
        if root.st_uid != uid or stat.S_IMODE(root.st_mode) != 0o700:
            os.close(self.directory)
            raise Refusal('capture_private_case_required')
        self.identity = (root.st_dev, root.st_ino)
        self.log = None
        try:
            self.log = self._create('host-journal.jsonl', readable=True)
            item = self._check(self.log)
            self.log_identity = (item.st_dev, item.st_ino)
        except BaseException:
            if self.log is not None:
                os.close(self.log)
            os.close(self.directory)
            raise

    def _create(self, name, *, readable=False):
        return os.open(name, (os.O_RDWR if readable else os.O_WRONLY) | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW
                       | os.O_CLOEXEC, 0o600, dir_fd=self.directory)

    def _check(self, descriptor, expected=None):
        item = os.fstat(descriptor)
        if (not stat.S_ISREG(item.st_mode) or item.st_uid != self.uid
                or item.st_nlink != 1 or stat.S_IMODE(item.st_mode) != 0o600
                or item.st_dev != self.identity[0]
                or (expected is not None and (item.st_dev, item.st_ino) != expected)):
            raise Refusal('capture_file_identity')
        return item

    def journal(self, record):
        if self.failed or self.closed:
            raise Refusal('capture_unavailable')
        try:
            raw = json.dumps(record, separators=(',', ':'), allow_nan=False).encode()+b'\n'
            if len(raw) > 65537 or self.journal_records >= 2048 or self.journal_bytes+len(raw) > 4194304:
                raise Refusal('capture_journal_budget')
            if self._check_log().st_size != self.journal_bytes:
                raise Refusal('capture_journal_size_changed')
            if os.write(self.log, raw) != len(raw):
                raise Refusal('capture_partial_journal')
            os.fsync(self.log)
            self.journal_bytes += len(raw)
            self.journal_records += 1
            self.journal_hash.update(raw)
        except BaseException:
            self.failed = True
            raise

    def raw(self, name, data):
        if (self.failed or self.closed or not isinstance(data, bytes)
                or re.fullmatch(r'(?:helper|trace|metadata_(?:[1-9][0-9]{0,2}))_(?:stdout|stderr)', name) is None
                or (name.startswith('metadata_') and int(name.split('_')[1]) > 256)):
            raise Refusal('capture_stream_shape_or_state')
        cap = 262144 if name.endswith('_stdout') else 4096
        if name == 'helper_stdout':
            cap = 6144
        saved = self.streams.get(name)
        descriptor = None
        try:
            if saved is None:
                descriptor = self._create(name+'.raw')
                item = self._check(descriptor)
                saved = dict(identity=(item.st_dev, item.st_ino), size=0, hash=hashlib.sha256())
                self.streams[name] = saved
            else:
                descriptor = os.open(name+'.raw', os.O_WRONLY | os.O_APPEND | os.O_NOFOLLOW
                                     | os.O_CLOEXEC, dir_fd=self.directory)
                item = self._check(descriptor, saved['identity'])
                if item.st_size != saved['size']:
                    raise Refusal('capture_external_size_change')
            if saved['size']+len(data) > cap:
                raise Refusal('capture_raw_budget')
            if os.write(descriptor, data) != len(data):
                raise Refusal('capture_partial_raw')
            os.fsync(descriptor)
            saved['hash'].update(data)
            saved['size'] += len(data)
        except BaseException:
            self.failed = True
            raise
        finally:
            if descriptor is not None:
                os.close(descriptor)

    def verify(self):
        """Re-read owned prefixes; this says nothing about process settlement."""
        if self.failed or self.closed:
            raise Refusal('capture_unavailable')
        current = os.stat(self.case, follow_symlinks=False)
        if (current.st_dev, current.st_ino) != self.identity:
            raise Refusal('capture_case_changed')
        result = {'host-journal': self._verify_journal()}
        for name, saved in self.streams.items():
            fd = os.open(name+'.raw', os.O_RDONLY | os.O_NOFOLLOW, dir_fd=self.directory)
            try:
                item = self._check(fd, saved['identity'])
                digest = hashlib.sha256()
                remaining = saved['size']
                while remaining:
                    chunk = os.read(fd, min(65536, remaining))
                    if not chunk:
                        raise Refusal('capture_short_read')
                    digest.update(chunk)
                    remaining -= len(chunk)
                if item.st_size != saved['size'] or digest.digest() != saved['hash'].digest():
                    raise Refusal('capture_prefix_changed')
                result[name] = dict(bytes=saved['size'], sha256=digest.hexdigest())
            finally:
                os.close(fd)
        os.fsync(self.directory)
        return result

    def _verify_journal(self):
        item = self._check_log()
        digest, offset = hashlib.sha256(), 0
        if item.st_size != self.journal_bytes:
            raise Refusal('capture_journal_size_changed')
        while offset < self.journal_bytes:
            data = os.pread(self.log, min(65536, self.journal_bytes-offset), offset)
            if not data:
                raise Refusal('capture_journal_short_read')
            digest.update(data)
            offset += len(data)
        if digest.digest() != self.journal_hash.digest():
            raise Refusal('capture_journal_changed')
        return dict(bytes=offset, sha256=digest.hexdigest())

    def _check_log(self):
        item = self._check(self.log, self.log_identity)
        named = os.stat('host-journal.jsonl', dir_fd=self.directory, follow_symlinks=False)
        if (not stat.S_ISREG(named.st_mode)
                or (named.st_dev, named.st_ino) != self.log_identity):
            raise Refusal('capture_journal_name_changed')
        return item

    def close(self):
        """Only the original settled controller may end descriptor custody."""
        if not self.closed:
            self.closed = True
            try:
                os.close(self.log)
            finally:
                os.close(self.directory)
