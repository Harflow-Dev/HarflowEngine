"""Pure fail-closed custody decisions; observations never confer product authority."""
from dataclasses import dataclass
import os
import uuid


class CustodyError(RuntimeError):
    pass


# Account that owns every private custody directory and file. The packet validators
# require os.getuid() to equal it; tests that use real files substitute their own uid.
OWNER_UID = 503


@dataclass(frozen=True)
class Identity:
    pid: int
    start_seconds: int
    start_microseconds: int
    boot_uuid: str

    def __post_init__(self):
        if (type(self.pid) is not int or not 1 < self.pid <= 2147483647
                or type(self.start_seconds) is not int or self.start_seconds <= 0
                or type(self.start_microseconds) is not int
                or not 0 <= self.start_microseconds < 1000000):
            raise CustodyError("invalid identity")
        try:
            normalized = str(uuid.UUID(self.boot_uuid))
        except (ValueError, TypeError, AttributeError) as exc:
            raise CustodyError("invalid boot") from exc
        if normalized != self.boot_uuid.lower():
            raise CustodyError("noncanonical boot")
        object.__setattr__(self, "boot_uuid", normalized)
