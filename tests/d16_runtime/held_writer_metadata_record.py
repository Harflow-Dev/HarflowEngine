"""Pure exact metadata records and scalar identity validation."""
from dataclasses import dataclass, fields

from .pid_trace_host import Refusal


@dataclass(frozen=True)
class MetadataKernelObservation:
    pid: int
    parent_pid: int
    uid: int
    boot: str
    birth_sec: int
    birth_usec: int
    kind: str
    status: int


@dataclass(frozen=True)
class CensusObservation:
    pid: int
    parent_pid: int
    real_uid: int
    effective_uid: int
    boot: str
    birth_sec: int
    birth_usec: int
    kind: str
    status: int


def validate_census(value, pid, *, expected_parent_pid, expected_boot):
    if type(value) is not CensusObservation:
        raise Refusal('census_identity_record_shape')
    row = {field.name: getattr(value, field.name) for field in fields(value)}
    if any(type(row[k]) is not int for k in
           ('pid', 'parent_pid', 'real_uid', 'effective_uid', 'birth_sec', 'birth_usec', 'status')):
        raise Refusal('census_identity_record_type')
    if (row['pid'] != pid or row['parent_pid'] != expected_parent_pid
            or row['real_uid'] != 503 or row['effective_uid'] != 0
            or type(row['boot']) is not str or row['boot'] != expected_boot
            or not 1 <= row['birth_sec'] <= 2**63-1
            or not 0 <= row['birth_usec'] <= 999999
            or type(row['kind']) is not str
            or not ((row['kind'] == 'live' and row['status'] in (2, 3))
                    or (row['kind'] == 'census-prereap' and row['status'] == 5))):
        raise Refusal('census_identity_record_mismatch')
    return row

def validate_identity(value, pid, *, expected_parent_pid, expected_boot, expected_uid, prereap_kind):
    if type(value) is not MetadataKernelObservation:
        raise Refusal('metadata_identity_record_shape')
    value = {field.name: getattr(value, field.name) for field in fields(value)}
    for field in ('pid', 'parent_pid', 'uid', 'birth_sec', 'birth_usec', 'status'):
        if type(value[field]) is not int:
            raise Refusal('metadata_identity_record_type')
    if (type(value['boot']) is not str or type(value['kind']) is not str):
        raise Refusal('metadata_identity_record_type')
    if (value['pid'] != pid or value['parent_pid'] != expected_parent_pid
            or value['uid'] != expected_uid
            or value['boot'] != expected_boot
            or not 0 < value['birth_sec'] <= 2**63 - 1
            or not 0 <= value['birth_usec'] < 1_000_000):
        raise Refusal('metadata_identity_record_mismatch')
    live = value['kind'] == 'live' and 1 <= value['status'] <= 4
    prereap = (prereap_kind is not None
               and value['kind'] == prereap_kind
               and value['status'] == 5)
    if not (live or prereap):
        raise Refusal('metadata_identity_record_kind')
    return dict(value)
