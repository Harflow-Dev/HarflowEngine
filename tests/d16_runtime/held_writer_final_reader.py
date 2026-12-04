"""Injected final-recorder reader, distinct from ready evidence and its deadline."""
import os
import stat
from copy import deepcopy

CLOCK_CAP = 32832

from .policy import CustodyError


class FinalReader:
    """Caller retains verified directory; filesystem has os-style descriptor methods.

    The separate recorder receives raw bytes and timing even when admission fails.
    It must retain receipts independently of this object's returned projection.
    """

    def __init__(self, directory_fd, *, expected_directory, deadline_ns, filesystem, now_ns, recorder):
        if type(directory_fd) is not int or directory_fd < 0:
            raise CustodyError('case directory descriptor')
        if type(deadline_ns) is not int or deadline_ns < 0:
            raise CustodyError('case deadline')
        self.deadline_ns = deadline_ns
        self.expected_directory = dict(expected_directory)
        self.directory_fd = directory_fd
        self.fs, self.now_ns, self.recorder = filesystem, now_ns, recorder
        self.last_ns = None
        self.receipts = []
        receipt = {'name': 'directory-pin', 'data': b'', 'refusal': None,
                   'expected_directory': dict(self.expected_directory), 'clocks': [], 'identities': []}
        self.receipts.append(receipt)
        active = None
        try:
            self.directory = self._stat(directory_fd, receipt, 'directory-original')
            receipt['actual_directory'] = self._directory_identity(self.directory)
            if (not stat.S_ISDIR(self.directory.st_mode)
                    or self._directory_identity(self.directory) != self.expected_directory):
                raise CustodyError('case directory kind/identity')
        except BaseException as exc:
            active = exc
            receipt['refusal'] = str(exc)
            raise
        finally:
            if active is None or isinstance(active, Exception):
                self.recorder('case-directory', deepcopy(receipt))
        self._post_archive(receipt, 'case-directory')

    @staticmethod
    def _directory_identity(value):
        return dict(device=value.st_dev, inode=value.st_ino, uid=value.st_uid, mode=value.st_mode)

    @staticmethod
    def _identity(value):
        return (value.st_dev, value.st_ino, value.st_mode, value.st_size,
                value.st_uid, value.st_nlink, value.st_mtime_ns, value.st_ctime_ns)

    def _clock(self, receipt, label):
        if len(receipt['clocks']) >= CLOCK_CAP:
            raise CustodyError('case clock receipt bound')
        value = self.now_ns()
        receipt['clocks'].append({'label': label, 'ns': value})
        if type(value) is not int or value < 0 or value > self.deadline_ns or (self.last_ns is not None and value < self.last_ns):
            raise CustodyError('case clock')
        self.last_ns = value

    def _stat(self, fd, receipt, label):
        self._clock(receipt, label + '-before-stat')
        value = self.fs.fstat(fd)
        identity = self._directory_identity(value) if stat.S_ISDIR(value.st_mode) else self._identity(value)
        receipt['identities'].append({'label': label, 'value': identity})
        self._clock(receipt, label + '-after-stat')
        return value

    def _open(self, name, receipt):
        self._clock(receipt, 'before_open_ns')
        fd = self.fs.open(name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_CLOEXEC, dir_fd=self.directory_fd)
        # Return ownership before a later clock can refuse.
        return fd

    def __call__(self, name, cap):
        receipt = {'name': name, 'data': b'', 'refusal': None, 'clocks': [], 'identities': []}
        self.receipts.append(receipt)
        fd = None
        active = None
        try:
            if type(name) is not str or name not in ('held-final.json', 'held-retained.json'):
                raise CustodyError('case fixed name')
            if type(cap) is not int or cap != {'held-final.json': 16384, 'held-retained.json': 33554432}[name]:
                raise CustodyError('case bound')
            self._clock(receipt, 'start_ns')
            if self._directory_identity(self._stat(self.directory_fd, receipt, 'directory-before')) != self.expected_directory:
                raise CustodyError('case directory changed')
            fd = self._open(name, receipt)
            self._clock(receipt, 'after_open_ns')
            before = self._stat(fd, receipt, 'file-before')
            receipt['before'] = self._identity(before)
            if not stat.S_ISREG(before.st_mode) or not 0 <= before.st_size <= cap:
                raise CustodyError('case file kind/bound')
            while len(receipt['data']) <= cap:
                self._clock(receipt, 'before_read_ns')
                requested = cap + 1 - len(receipt['data'])
                chunk = self.fs.read(fd, requested)
                if type(chunk) is not bytes:
                    raise CustodyError('case read type')
                receipt['data'] += chunk[:requested]
                if len(chunk) > requested:
                    raise CustodyError('case read exceeded request')
                self._clock(receipt, 'after_read_ns')
                if not chunk or len(receipt['data']) > cap:
                    break
            after = self._stat(fd, receipt, 'file-after')
            receipt['after'] = self._identity(after)
            # Reopen the fixed name to prove its current directory entry still binds this file.
            named_fd = self._open(name, receipt)
            named_active = None
            try:
                self._clock(receipt, 'after_named_open_ns')
                named = self._stat(named_fd, receipt, 'file-reopened')
            except BaseException as exc:
                named_active = exc
                raise
            finally:
                self._close(named_fd, named_active)
            if (self._identity(before) != self._identity(after)
                    or self._identity(before) != self._identity(named)
                    or len(receipt['data']) != before.st_size
                    or self._directory_identity(self._stat(self.directory_fd, receipt, 'directory-after')) != self.expected_directory):
                raise CustodyError('case identity/content changed')
            self._clock(receipt, 'end_ns')
            result = dict(data=receipt['data'], device=before.st_dev, inode=before.st_ino, kind='regular')
        except BaseException as exc:
            active = exc
            receipt['refusal'] = str(exc)
            raise
        finally:
            self._finish(fd, receipt, active)
        self._post_archive(receipt, 'case-read')
        return result

    def _close(self, fd, active):
        try:
            self.fs.close(fd)
        except BaseException:
            if active is None or isinstance(active, Exception):
                raise

    def _finish(self, fd, receipt, active):
        try:
            if fd is not None:
                self._close(fd, active)
            if active is None or isinstance(active, Exception):
                self._clock(receipt, 'closed_ns')
        except BaseException as exc:
            receipt['refusal'] = receipt['refusal'] or str(exc)
            active = exc
            raise
        finally:
            if active is None or isinstance(active, Exception):
                self.recorder('case-read', deepcopy(receipt))

    def _post_archive(self, receipt, label):
        try:
            self._clock(receipt, 'archived_ns')
            self.recorder(label + '-superseding', deepcopy(receipt))
            self._clock(receipt, 'superseding_archived_ns')
        except BaseException as exc:
            receipt['refusal'] = str(exc)
            if isinstance(exc, Exception):
                self.recorder(label + '-refusal-superseding', deepcopy(receipt))
            raise
