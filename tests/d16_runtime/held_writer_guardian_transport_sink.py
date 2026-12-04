"""Injected one-use original-recorder publication; no filesystem provider or cleanup."""
from copy import deepcopy
from dataclasses import dataclass
import hashlib
import os
import re

from .held_writer_guardian_transport_codec import decode
from .held_writer_owner_handoff import (
    Context, Handoff, Initialized, ClaimResult, Classification,
)
from .held_writer_private_claim import PrivateClaim, Binding, Prepared
from .held_writer_private_claim_verify import (
    require, identity, directory, named, regular, exact_bytes,
)

NAME = 'held-guardian-transport.json'


class _GuardedFilesystem:
    """Guard each injected call and retain its return before the post-call gate."""
    def __init__(self, original):
        self.original = original

    def __getattr__(self, name):
        def invoke(*args, **kwargs):
            owner = self.original

            def observed():
                result = getattr(owner.fs, name)(*args, **kwargs)
                # One last return per fixed operation bounds diagnostics even
                # when exact readback receives one-byte short reads.
                owner.effects[name] = dict(args=args, kwargs=dict(kwargs), result=result)
                if name == 'open':
                    owner.fd = result
                    owner.handles.append(result)
                elif name == 'write':
                    owner.write_receipt = result
                elif name == 'sync':
                    key = 'file' if args[0] == owner.fd else 'recorder'
                    owner.sync_receipts[key] = result
                return result

            return owner.guard.call(observed)
        return invoke


@dataclass(frozen=True)
class Publication:
    """Durable private publication acknowledgment, never release authority."""
    context: Context
    recorder_fd: int
    recorder_identity: tuple
    file_fd: int
    file_identity: tuple
    sha256: str


class Original:
    """Required injected ports, retained originals and no retry after any call.

    The exact Handoff guard retains the first interruption. Acquired descriptors
    remain owned here even on refusal; no close or namespace cleanup is selected.
    As with PrivateClaim, an asynchronous interruption between an injected open's
    return and Python assignment can leave an unregistered handle, never retry
    authority. sync(fd) must return exactly True.
    """
    def __init__(self, context, handoff, initialized, private_claim, *, expected,
                 attempt, filesystem):
        require(type(context) is Context and type(handoff) is Handoff,
                'original context and guard')
        require(type(private_claim) is PrivateClaim and type(initialized) is Initialized,
                'original initializer and private owner')
        self.context, self.guard = context, handoff
        self.initialized, self.owner = initialized, private_claim
        self.claim = initialized.claim
        self.binding, self.prepared = context.binding, initialized.binding
        self.parent, self.recorder = private_claim.parent, private_claim.recorder
        self.claim_fd = private_claim.claim_fd
        self.claim_receipt = self.claim.receipt if type(self.claim) is ClaimResult else None
        self.expected, self.attempt = deepcopy(expected), attempt
        self.fs = filesystem
        self.guarded_fs = _GuardedFilesystem(self)
        self.used = False
        self.state = 'not-attempted'
        self.fd = self.receipt = self.publication = self.refusal = None
        self.file_identity = self.recorder_identity = None
        self.sync_receipts = {}
        self.effects = {}
        self.write_receipt = None
        self.handles, self.observed_named = [], []

    def _context(self, context):
        g, o, i, c = self.guard, self.owner, self.initialized, self.claim
        require(context is self.context and g.context is context
                and g.used and g.validated_context, 'original admitted inner context')
        require(g.initialized is i and g.claimed is c
                and type(i) is Initialized and i.context is context
                and i.classification is Classification.ACCEPTED
                and i.claim is c and type(c) is ClaimResult
                and c.context is context and c.classification is Classification.ACCEPTED,
                'original accepted initializer and claim')
        require(type(self.binding) is Binding and type(self.prepared) is Prepared
                and context.binding is self.binding and i.binding is self.prepared
                and o.context is context and o.binding is self.binding
                and o.claim_result is c and c.original == self.claim_fd
                and type(self.claim_fd) is int and self.claim_fd >= 0
                and o.claim_fd == self.claim_fd and o.parent == self.parent
                and o.recorder == self.recorder and o.fs is self.fs
                and self.claim_fd in o.handles and self.recorder in o.handles
                and self.parent in o.handles, 'original descriptor provenance')
        require(type(c.receipt) is bytes and c.receipt == self.claim_receipt
                and o.claim_state == 'verified-consumed', 'original retained claim receipt')

    def _candidate(self, raw):
        b, p, e = self.binding, self.prepared, self.expected
        require(type(self.attempt) is str and re.fullmatch('[0-9a-f]{32}', self.attempt)
                and type(e) is dict and e.get('attempt') == self.attempt,
                'independently pinned attempt')
        require(e.get('packet') == b.packet_sha256 and e.get('lane_nonce') == b.lane_nonce
                and e.get('boot') == b.boot and e.get('case_nonce') == p.nonce
                and e.get('claim_sha256') == hashlib.sha256(self.claim_receipt).hexdigest(),
                'exact local receipt binding')
        pin = p.recorder_identity
        require(type(pin) is tuple and len(pin) == 4
                and e.get('recorder') == dict(zip(('device', 'inode', 'uid', 'mode'), pin)),
                'prepared recorder expectation')
        decode(raw, expected=e)
        return pin

    def _recorder(self, pin):
        b, fs = self.binding, self.guarded_fs
        directory(fs, self.parent, b.parent_identity)
        require(identity(fs.path_stat(b.parent_path)) == b.parent_identity,
                'original private parent path')
        directory(fs, self.recorder, pin)
        require(identity(named(fs, self.parent, b.recorder_name, self.recorder,
                               self.observed_named)) == pin, 'original named recorder')

    def _publish(self, context, raw):
        self._context(context)
        pin = self._candidate(raw)
        self.recorder_identity = pin
        self._recorder(pin)
        fs = self.guarded_fs
        exact_bytes(fs, self.parent, self.binding.claim_name, self.claim_fd,
                    self.claim_receipt, 0o600, self.observed_named)
        self.receipt = raw
        self.state = 'unknown-consumption'
        fs.open(NAME, os.O_RDWR | os.O_CREAT | os.O_EXCL
                | os.O_NOFOLLOW | os.O_CLOEXEC, 0o600, dir_fd=self.recorder)
        self.file_identity = file_pin = identity(regular(fs, self.fd, 0o600))
        written = fs.write(self.fd, raw)
        require(type(written) is int and written == len(raw), 'complete transport write')
        require(exact_bytes(fs, self.recorder, NAME, self.fd, raw, 0o600,
                            self.observed_named) == file_pin, 'original transport file')
        fs.sync(self.fd)
        require(self.sync_receipts['file'] is True, 'positive transport file sync')
        fs.sync(self.recorder)
        require(self.sync_receipts['recorder'] is True, 'positive original recorder sync')
        self._recorder(pin)
        require(exact_bytes(fs, self.recorder, NAME, self.fd, raw, 0o600,
                            self.observed_named) == file_pin, 'final transport identity')
        self._context(context)
        self.publication = Publication(context, self.recorder, pin, self.fd,
                                       file_pin, hashlib.sha256(raw).hexdigest())
        self.state = 'verified'
        return self.publication

    def publish(self, context, raw):
        """Consume before checks, and preserve the first original adverse result."""
        require(not self.used, 'transport sink already consumed')
        self.used = True
        self.receipt = raw
        try:
            return self.guard.call(self._publish, context, raw)
        except BaseException as exc:
            self.refusal = exc
            raise
