"""Closed evidence values for the injected cooperative guardian."""
from dataclasses import dataclass


@dataclass(frozen=True)
class Enrollment:
    boot: str
    fake: str
    writer: str
    owner: str


@dataclass(frozen=True)
class Admission:
    enrollment: Enrollment


@dataclass(frozen=True)
class Ready:
    pass


@dataclass(frozen=True)
class Input:
    kind: str


@dataclass(frozen=True)
class PreClose:
    observed_at: float


@dataclass(frozen=True)
class FakeClose:
    status: str


@dataclass(frozen=True)
class Observation:
    role: str
    boot: str
    identity: str
    start: float
    end: float
    outcome: str
    contrary: bool


@dataclass(frozen=True)
class FinalCustody:
    boot: str
    roles_absent: bool
    discovery_absent: bool
    holders_clear: bool
    observed_at: float
    known_not_acquired: bool = False


@dataclass(frozen=True)
class OwnedCustody:
    complete: bool
    clean: bool
    observed_at: float


@dataclass(frozen=True)
class Result:
    receipts: tuple
    reasons: tuple[str, ...]
    qualification_candidate: bool
    return_allowed: bool
    retain_required: bool
