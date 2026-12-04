"""Injected conditional exclusion coordinator; no native or runtime binding."""
from dataclasses import dataclass
from enum import Enum
from typing import Protocol


@dataclass(frozen=True)
class FileIdentity:
    device: int
    inode: int


@dataclass(frozen=True)
class ProcessIdentity:
    pid: int
    uid: int
    start: str
    boot: str


@dataclass(frozen=True)
class LaneBinding:
    packet: str
    nonce: str
    wrapper: ProcessIdentity
    lock: FileIdentity
    holder: FileIdentity
    holder_bytes: bytes


@dataclass(frozen=True)
class BoundLock:
    """Opaque descriptors remain owned by the port even on interruption."""
    binding: LaneBinding
    parent_handle: object
    lock_handle: object


@dataclass(frozen=True)
class OriginalWait:
    identity: ProcessIdentity
    raw_status: int


class Probe(Enum):
    IDLE = "idle"
    BUSY = "busy"
    UNKNOWN = "unknown"


class Disposition(Enum):
    SETTLED_HEALTHY = 80
    SETTLED_FAILED = 81
    PRE_EFFECT_REFUSAL = 82


class ClaimState(Enum):
    ABSENT_UNCONSUMED = "absent-unconsumed"
    VERIFIED_CONSUMED = "verified-consumed"


@dataclass(frozen=True)
class ReleaseProof:
    """Value returned only by the later authenticated, no-follow proof reader.

    The reader must establish the complete original roster from its pinned
    source, not merely trust a self-reported roster in an untrusted receipt.
    Settled effects include all actor, collector and guardian custody checks.
    """
    binding: LaneBinding
    child: ProcessIdentity
    disposition: Disposition
    claim: ClaimState
    required_originals: tuple[ProcessIdentity, ...]
    original_waits: tuple[OriginalWait, ...]
    digest: str


@dataclass(frozen=True)
class WrapperAudit:
    binding: LaneBinding
    child_wait: OriginalWait
    proof: ReleaseProof


class Outcome(Enum):
    REFUSED = "refused-before-acquisition"
    RETAINED = "retained"
    RELEASED = "released"


class LanePorts(Protocol):
    """Closed native binding is intentionally absent from this module.

    acquire publishes the exclusive no-follow holder and returns a bound lock,
    or None for refusal. Any possibly acquired directory survives exceptions.
    verify_lock requires exact parent/path/descriptor, holder identity/bytes,
    regular holder and no extra entries. remove_directory repeats the fresh
    path/descriptor identity check, allowing only the now-absent known holder.
    All removals are descriptor-relative, ordinary and single-attempt.
    """
    def probe(self) -> Probe: ...
    def acquire(self, packet: str, nonce: str,
                wrapper: ProcessIdentity) -> BoundLock | None: ...
    def verify_lock(self, lock: BoundLock) -> bool: ...
    def sleep(self, seconds: int) -> None: ...
    def start(self, lock: BoundLock) -> ProcessIdentity: ...
    def wait_original(self, child: ProcessIdentity) -> OriginalWait: ...
    def read_verified_proof(self, lock: BoundLock,
                            child: ProcessIdentity) -> ReleaseProof | None: ...
    def persist_audit(self, audit: WrapperAudit) -> bool: ...
    def unlink_holder(self, lock: BoundLock) -> bool: ...
    def remove_directory(self, lock: BoundLock) -> bool: ...


def _hex(value: object, length: int) -> bool:
    return (type(value) is str and len(value) == length
            and all(char in "0123456789abcdef" for char in value))


def _identity(value: object, boot: str) -> bool:
    return (type(value) is ProcessIdentity and type(value.pid) is int
            and 0 < value.pid <= 0x7FFFFFFF and type(value.uid) is int
            and 0 <= value.uid <= 0xFFFFFFFF and type(value.start) is str
            and bool(value.start) and type(value.boot) is str
            and bool(value.boot) and value.boot == boot)


def _exited(status: int) -> bool:
    # Native waitpid normal-exit status, with no upper/unused status bits.
    return type(status) is int and 0 <= status <= 0xFF00 and status & 0xFF == 0


def _positive(proof: ReleaseProof, lock: BoundLock,
              observed: OriginalWait) -> bool:
    if (type(proof) is not ReleaseProof or type(observed) is not OriginalWait
            or proof.binding != lock.binding or proof.child != observed.identity
            or not isinstance(proof.disposition, Disposition)
            or not _exited(observed.raw_status)
            or observed.raw_status >> 8 != proof.disposition.value
            or not _hex(proof.digest, 64)
            or type(proof.required_originals) is not tuple
            or type(proof.original_waits) is not tuple
            or any(type(wait) is not OriginalWait for wait in proof.original_waits)
            or any(not _identity(identity, lock.binding.wrapper.boot)
                   for identity in proof.required_originals)
            or any(not _identity(wait.identity, lock.binding.wrapper.boot)
                   for wait in proof.original_waits)):

        return False
    expected_claim = (ClaimState.ABSENT_UNCONSUMED
                      if proof.disposition is Disposition.PRE_EFFECT_REFUSAL
                      else ClaimState.VERIFIED_CONSUMED)
    identities = tuple(wait.identity for wait in proof.original_waits)
    if (proof.claim is not expected_claim or not proof.required_originals
            or len(set(proof.required_originals)) != len(proof.required_originals)
            or len({identity.pid for identity in identities}) != len(identities)
            or len(set(identities)) != len(identities)
            or set(identities) != set(proof.required_originals)
            or observed not in proof.original_waits):
        return False
    return all(wait.identity.boot == lock.binding.wrapper.boot
               and type(wait.raw_status) is int and wait.raw_status >= 0
               and (_exited(wait.raw_status)
                     or (0 < wait.raw_status < 0x100
                         and wait.raw_status & 0x7F not in (0, 0x7F)))
               for wait in proof.original_waits)


def run_lane(ports: LanePorts, packet: str, nonce: str,
             wrapper: ProcessIdentity) -> Outcome:
    """Run once; exceptions and interruptions deliberately perform no cleanup."""
    if (not _hex(packet, 64) or not _hex(nonce, 32)
            or type(wrapper) is not ProcessIdentity
            or not _identity(wrapper, wrapper.boot) or wrapper.uid != 503
            or ports.probe() is not Probe.IDLE):
        return Outcome.REFUSED
    lock = ports.acquire(packet, nonce, wrapper)
    if lock is None:
        return Outcome.REFUSED
    if (type(lock) is not BoundLock or type(lock.binding) is not LaneBinding
            or lock.binding.packet != packet or lock.binding.nonce != nonce
            or lock.binding.wrapper != wrapper or not ports.verify_lock(lock)):
        return Outcome.RETAINED
    while True:
        probe = ports.probe()
        if probe is Probe.IDLE:
            break
        if probe is not Probe.BUSY:
            return Outcome.RETAINED
        ports.sleep(30)
    if not ports.verify_lock(lock):
        return Outcome.RETAINED
    child = ports.start(lock)
    if (not _identity(child, wrapper.boot) or child.uid != 503
            or child.pid == wrapper.pid):
        return Outcome.RETAINED
    observed = ports.wait_original(child)
    if type(observed) is not OriginalWait or observed.identity != child:
        return Outcome.RETAINED
    proof = ports.read_verified_proof(lock, child)
    if proof is None or not _positive(proof, lock, observed):
        return Outcome.RETAINED
    if not ports.persist_audit(WrapperAudit(lock.binding, observed, proof)):
        return Outcome.RETAINED
    if not ports.verify_lock(lock) or not ports.unlink_holder(lock):
        return Outcome.RETAINED
    if not ports.remove_directory(lock):
        return Outcome.RETAINED
    return Outcome.RELEASED
