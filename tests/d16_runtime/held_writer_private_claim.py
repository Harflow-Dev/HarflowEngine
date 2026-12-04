"""Fake-only injected one-use private claim and initialization ports.

No filesystem, identity, synchronization or initializer implementation is selected
here. All originals and partial objects remain owned by the caller on failure.
"""
from dataclasses import dataclass
import hashlib
import json
import os
from pathlib import PurePosixPath
import re

from .held_writer_owner_handoff import Context, ClaimResult, Initialized, Classification
from .held_writer_private_claim_verify import (
    require, identity, directory, named, exact_bytes, open_directory, open_file, layout, regular,
)


@dataclass(frozen=True)
class Binding:
    parent_path: str
    parent_identity: tuple
    claim_name: str
    case_name: str
    recorder_name: str
    packet_sha256: str
    lane_nonce: str
    session: str
    boot: str
    ctl: str
    ctl_sha256: str
    observer: str
    observer_sha256: str
    subject_commit: str
    sources: tuple
    initializer_source: object


@dataclass(frozen=True)
class Prepared:
    case_path: str
    recorder_path: str
    case_identity: tuple
    recorder_identity: tuple
    nonce: str
    spec_bytes: bytes


def _hex(value, length):
    return type(value) is str and re.fullmatch('[0-9a-f]{%d}' % length, value) is not None


def _absolute_path(value):
    return (type(value) is str and value.startswith('/') and not value.startswith('//')
            and str(PurePosixPath(value)) == value and '..' not in PurePosixPath(value).parts
            and '\x00' not in value and not any(c.isspace() for c in value))


def _binding(value):
    require(type(value) is Binding, 'closed private binding')
    names = (value.claim_name, value.case_name, value.recorder_name)
    require(len(set(names)) == 3 and all(type(n) is str and
            re.fullmatch(r'[A-Za-z0-9][A-Za-z0-9_.-]{0,119}', n) for n in names),
            'distinct ASCII private basenames')
    require(_absolute_path(value.parent_path), 'private parent path')
    require(_absolute_path(value.ctl) and _absolute_path(value.observer),
            'canonical executable paths')
    require(type(value.parent_identity) is tuple and len(value.parent_identity) == 4
            and all(type(n) is int for n in value.parent_identity)
            and value.parent_identity[0] >= 0 and value.parent_identity[1] > 0
            and value.parent_identity[2] == 503, 'private parent pin')
    require(all(_hex(n, 64) for n in (value.packet_sha256, value.ctl_sha256,
            value.observer_sha256)) and _hex(value.lane_nonce, 32)
            and _hex(value.subject_commit, 40), 'closed binding digests')
    require(all(type(n) is str and 0 < len(n) <= 4096 for n in
            (value.session, value.boot, value.ctl, value.observer))
            and value.initializer_source is not None, 'closed binding provenance')
    require(type(value.sources) is tuple and 1 <= len(value.sources) <= 64,
            'immutable source manifest')
    sources = {}
    for item in value.sources:
        require(type(item) is tuple and len(item) == 3, 'source entry')
        name, data, digest = item
        require(type(name) is str and re.fullmatch(r'(?:[a-z][a-z0-9_]{0,119}|__init__)\.py', name)
                and name not in sources and type(data) is bytes and len(data) <= 131072
                and _hex(digest, 64) and hashlib.sha256(data).hexdigest() == digest,
                'source identity')
        sources[name] = (data, digest)
    require({'fake_agent.py', 'held_case.py', 'case.py'} <= sources.keys()
            and sum(len(v[0]) for v in sources.values()) <= 4194304,
            'initializer source closure')
    return sources


class PrivateClaim:
    """Mandatory ports; sync(fd) must return exactly True on positive receipt.

    filesystem is os-shaped plus path_stat(path), an independent no-follow path
    identity observation. creation_mask is a read-only independently verified mask
    provider. verify_initializer(callable, source_binding, sources) returns True.
    No descriptors are closed here, including after interruption. Python cannot
    atomically register a returned descriptor with an asynchronous interruption;
    an interruption between port return and registration may leave an unrecorded
    handle. It grants no retry, closure or absence proof.
    """
    def __init__(self, context, binding, *, filesystem, getuid, geteuid,
                 creation_mask, verify_initializer, initializer):
        require(type(context) is Context and context.binding is binding,
                'original typed context binding')
        self.sources = _binding(binding)
        self.context, self.binding, self.fs = context, binding, filesystem
        self.getuid, self.geteuid, self.creation_mask = getuid, geteuid, creation_mask
        self.verify_initializer, self.initializer = verify_initializer, initializer
        self.handles = []
        self.called = self.initiated = self.consumed = self.initializer_used = False
        self.claim_state = 'not-attempted'
        self.claim_result = None
        self.parent = self.claim_fd = self.root = self.recorder = None
        self.observed = []
        self.observed_named = []

    def _parent(self):
        pin = directory(self.fs, self.parent, self.binding.parent_identity)
        observed = identity(self.fs.path_stat(self.binding.parent_path))
        self.observed.append(observed)
        require(observed == pin, 'original parent path')

    def _receipt(self):
        b = self.binding
        return (json.dumps(dict(packet_sha256=b.packet_sha256, lane_nonce=b.lane_nonce,
                session=b.session, boot=b.boot, claim=b.claim_name,
                case=b.case_name, recorder=b.recorder_name), sort_keys=True) + '\n').encode()

    def claim(self, context):
        require(context is self.context and not self.called, 'one original claim')
        self.called = True
        uid, euid = self.getuid(), self.geteuid()
        require(type(uid) is int and type(euid) is int and uid == euid == 503,
                'independent real/effective UID')
        mask = self.creation_mask()
        require(type(mask) is int and 0 <= mask <= 0o777 and mask & 0o700 == 0,
                'verified private creation mask')
        self.parent = self.fs.open(self.binding.parent_path,
            os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC)
        self.handles.append(self.parent)
        self._parent()
        for name in (self.binding.claim_name, self.binding.case_name, self.binding.recorder_name):
            try:
                self.fs.stat(name, dir_fd=self.parent, follow_symlinks=False)
            except FileNotFoundError:
                continue
            require(False, 'private name already present')
        self._parent()
        receipt = self._receipt()
        require(0 < len(receipt) <= 8192, 'bounded exact claim receipt')
        self.initiated = True
        self.claim_state = 'unknown-consumption'
        self.claim_fd = self.fs.open(self.binding.claim_name,
            os.O_RDWR | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW | os.O_CLOEXEC,
            0o600, dir_fd=self.parent)
        self.consumed = True
        self.claim_state = 'consumed-unverified'
        self.handles.append(self.claim_fd)
        regular(self.fs, self.claim_fd, 0o600)
        require(self.fs.write(self.claim_fd, receipt) == len(receipt), 'full original claim write')
        exact_bytes(self.fs, self.parent, self.binding.claim_name, self.claim_fd, receipt, 0o600, self.observed_named)
        require(self.fs.sync(self.claim_fd) is True and self.fs.sync(self.parent) is True,
                'positive claim and parent synchronization')
        self._parent()
        exact_bytes(self.fs, self.parent, self.binding.claim_name, self.claim_fd, receipt, 0o600, self.observed_named)
        self.claim_state = 'verified-consumed'
        self.claim_result = ClaimResult(context, Classification.ACCEPTED, self.claim_fd, receipt)
        return self.claim_result

    def _create(self, name):
        self.fs.mkdir(name, 0o700, dir_fd=self.parent)
        fd, pin = open_directory(self.fs, self.parent, name, self.handles, self.observed_named)
        require(not self.fs.listdir(fd), 'new private directory empty')
        return fd, pin

    def initialize(self, context, claim):
        require(context is self.context and claim is self.claim_result
                and claim is not None and not self.initializer_used, 'verified original claim')
        self.initializer_used = True
        self._parent()
        exact_bytes(self.fs, self.parent, self.binding.claim_name, self.claim_fd, claim.receipt, 0o600, self.observed_named)
        self.root, root_pin = self._create(self.binding.case_name)
        self.recorder, recorder_pin = self._create(self.binding.recorder_name)
        require(root_pin != recorder_pin, 'separate case recorder identities')
        b = self.binding
        require(self.verify_initializer(self.initializer, b.initializer_source, b.sources) is True,
                'captured initializer closure')
        # The captured initializer reopens by path without an expected leaf inode.
        # A cooperative same-user swap can receive writes before these bookends
        # refuse it; retain the observed substitute and all partial objects.
        self.initializer(b.parent_path + '/' + b.case_name, parent_device=b.parent_identity[0],
            parent_inode=b.parent_identity[1], uid=503, ctl=b.ctl, ctl_sha256=b.ctl_sha256,
            observer=b.observer, observer_sha256=b.observer_sha256, subject_commit=b.subject_commit,
            source_bytes={n: v[0] for n, v in self.sources.items()},
            source_hashes={n: v[1] for n, v in self.sources.items()})
        return self._verify_initialized(claim, root_pin, recorder_pin)

    def _verify_initialized(self, claim, root_pin, recorder_pin):
        b, fs = self.binding, self.fs
        self._parent()
        require(identity(named(fs, self.parent, b.case_name, self.root, self.observed_named)) == root_pin,
                'original case after initializer')
        marker = open_file(fs, self.root, '.d16-case', self.handles)
        info = regular(fs, marker, 0o600)
        require(info.st_size == 32, 'case nonce length')
        fs.lseek(marker, 0, os.SEEK_SET)
        nonce_bytes = fs.read(marker, 33)
        require(type(nonce_bytes) is bytes and re.fullmatch(b'[0-9a-f]{32}', nonce_bytes)
                and nonce_bytes.decode() != b.lane_nonce, 'distinct bound case nonce')
        exact_bytes(fs, self.root, '.d16-case', marker, nonce_bytes, 0o600, self.observed_named)
        spec = dict(mode='output-control', nonce=nonce_bytes.decode(), ctl=b.ctl,
            ctl_sha256=b.ctl_sha256, observer=b.observer, observer_sha256=b.observer_sha256,
            subject_source_commit=b.subject_commit, fake_sha256=self.sources['fake_agent.py'][1],
            custody_source_sha256={n: v[1] for n, v in self.sources.items()})
        encoded = (json.dumps(spec, sort_keys=True) + '\n').encode()
        require(len(encoded) <= 16384, 'bounded exact spec')
        spec_fd = open_file(fs, self.root, 'spec.json', self.handles)
        exact_bytes(fs, self.root, 'spec.json', spec_fd, encoded, 0o600, self.observed_named)
        records = layout(fs, self.root, self.handles, self.sources['fake_agent.py'][0], self.observed_named)
        for parent, name, fd, pin in records:
            require(identity(named(fs, parent, name, fd, self.observed_named)) == pin, 'initialized directory bookend')
        require(identity(named(fs, self.parent, b.case_name, self.root, self.observed_named)) == root_pin,
                'original case final named bookend')
        exact_bytes(fs, self.root, '.d16-case', marker, nonce_bytes, 0o600, self.observed_named)
        exact_bytes(fs, self.root, 'spec.json', spec_fd, encoded, 0o600, self.observed_named)
        directory(fs, self.root, root_pin)
        directory(fs, self.recorder, recorder_pin)
        require(identity(named(fs, self.parent, b.recorder_name, self.recorder, self.observed_named)) == recorder_pin
                and not fs.listdir(self.recorder), 'original empty recorder')
        self._parent()
        exact_bytes(fs, self.parent, b.claim_name, self.claim_fd, claim.receipt, 0o600, self.observed_named)
        prepared = Prepared(b.parent_path + '/' + b.case_name,
            b.parent_path + '/' + b.recorder_name, root_pin, recorder_pin,
            nonce_bytes.decode(), encoded)
        return Initialized(self.context, claim, Classification.ACCEPTED, prepared)
