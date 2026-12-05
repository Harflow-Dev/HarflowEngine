"""Opt-in in-process identity observations for retained metadata originals.

No provider is selected here. Pinned argv describes acquisition, not an observed
executable. Identity observations do not establish settlement or readiness.
"""
from copy import deepcopy
from dataclasses import dataclass, fields
import re

from .held_writer_collector_original_receipts import OriginalReceiptTransport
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


CENSUS_ARGV = ('/bin/ps', '-axo', 'pid=,ppid=,uid=,comm=')


def bind_census_provider(sample):
    """Adapt the trusted scalar aperture without admitting foreign record types."""
    if not callable(sample):
        raise Refusal('census_identity_provider_required')
    def query(child):
        raw = sample(child)
        if type(raw) is not tuple or len(raw) != 9:
            raise Refusal('census_identity_aperture_shape')
        if (any(type(raw[i]) is not int for i in (0,1,2,3,5,6,8))
                or any(type(raw[i]) is not str or len(raw[i]) > 64 for i in (4,7))):
            raise Refusal('census_identity_aperture_type')
        return CensusObservation(*raw)
    return query


class OwnedMetadataIdentityTransport(OriginalReceiptTransport):
    """Query once before the exact original's first possible native poll.

    ``metadata_query(child)`` returns an exact MetadataKernelObservation.
    The injected provider must independently justify its native semantics.
    An explicitly admitted prereap kind additionally permits Darwin status 5; live status is 1 through 4.
    Ordinary refusal leaves owned wait/EOF collection available; interruption
    latches the transport without a fallback poll or another identity query.
    """

    def __init__(self, config, *, metadata_query, expected_parent_pid,
                 expected_boot, expected_uid=503, prereap_kind=None, census_query=None, **kwargs):
        if ((census_query is not None and not callable(census_query))
                or not callable(metadata_query)
                or type(expected_parent_pid) is not int or not 1 <= expected_parent_pid <= 2**31 - 1
                or type(expected_boot) is not str or re.fullmatch(r'[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}',
                                expected_boot) is None
                or type(expected_uid) is not int or expected_uid != 503
                or (prereap_kind is not None and
                    (type(prereap_kind) is not str or re.fullmatch(r'[a-z][a-z0-9_-]{0,63}', prereap_kind) is None
                     or prereap_kind == 'live'))):
            raise Refusal('metadata_identity_configuration')
        self._census_query = census_query
        self._census_binding = census_query
        self._acquired_argv = {}
        self._census_roles = set()
        self._metadata_query = metadata_query
        self._identity_parent = expected_parent_pid
        self._identity_boot = expected_boot
        self._identity_uid = expected_uid
        self._prereap_kind = prereap_kind
        self._identity_rows = {}
        self._identity_interruption = None
        self._identity_query_active = False
        super().__init__(config, **kwargs)

    def _start(self, role, argv, *, control=False):
        if self._census_binding is not None:
            if self._census_query is not self._census_binding:
                raise Refusal('census_identity_port_changed')
            if role in self._acquired_argv or role in self.registry:
                raise Refusal('census_identity_duplicate_acquisition')
            captured = tuple(argv)
            if captured and captured[0] == '/bin/ps' and captured != CENSUS_ARGV:
                raise Refusal('census_identity_unadmitted_argv')
            self._acquired_argv[role] = captured
            if captured == CENSUS_ARGV:
                if not role.startswith('metadata_'):
                    raise Refusal('census_identity_unadmitted_role')
                self._census_roles.add(role)
        return super()._start(role, argv, control=control)

    def _census_bound(self, role, child):
        argv = self._acquired_argv[role]
        if (self._census_query is not self._census_binding
                or not callable(self._census_query) or argv != CENSUS_ARGV or self.registry[role]['argv'] != argv
                or self._receipts[role]['argv'] != list(argv)
                or type(child.args) not in (tuple, list) or tuple(child.args) != argv):
            raise Refusal('census_identity_argv_changed')

    def _validate_census(self, value, pid):
        if type(value) is not CensusObservation:
            raise Refusal('census_identity_record_shape')
        row = {field.name: getattr(value, field.name) for field in fields(value)}
        if any(type(row[k]) is not int for k in
               ('pid', 'parent_pid', 'real_uid', 'effective_uid', 'birth_sec', 'birth_usec', 'status')):
            raise Refusal('census_identity_record_type')
        if (row['pid'] != pid or row['parent_pid'] != self._identity_parent
                or row['real_uid'] != 503 or row['effective_uid'] != 0
                or type(row['boot']) is not str or row['boot'] != self._identity_boot
                or not 1 <= row['birth_sec'] <= 2**63-1
                or not 0 <= row['birth_usec'] <= 999999
                or type(row['kind']) is not str
                or not ((row['kind'] == 'live' and row['status'] in (2, 3))
                        or (row['kind'] == 'census-prereap' and row['status'] == 5))):
            raise Refusal('census_identity_record_mismatch')
        return row

    def _validate_identity(self, value, pid):
        if type(value) is not MetadataKernelObservation:
            raise Refusal('metadata_identity_record_shape')
        value = {field.name: getattr(value, field.name) for field in fields(value)}
        for field in ('pid', 'parent_pid', 'uid', 'birth_sec', 'birth_usec', 'status'):
            if type(value[field]) is not int:
                raise Refusal('metadata_identity_record_type')
        if (type(value['boot']) is not str or type(value['kind']) is not str):
            raise Refusal('metadata_identity_record_type')
        if (value['pid'] != pid or value['parent_pid'] != self._identity_parent
                or value['uid'] != self._identity_uid
                or value['boot'] != self._identity_boot
                or not 0 < value['birth_sec'] <= 2**63 - 1
                or not 0 <= value['birth_usec'] < 1_000_000):
            raise Refusal('metadata_identity_record_mismatch')
        live = value['kind'] == 'live' and 1 <= value['status'] <= 4
        prereap = (self._prereap_kind is not None
                   and value['kind'] == self._prereap_kind
                   and value['status'] == 5)
        if not (live or prereap):
            raise Refusal('metadata_identity_record_kind')
        return dict(value)

    @staticmethod
    def _observation(value):
        # Only the exact frozen row can contribute scalar observation facts.
        if type(value) not in (MetadataKernelObservation, CensusObservation):
            return dict(returned_type=type(value).__name__[:64])
        return {key: (item[:256] if type(item) is str else item)
                for key, item in ((field.name, getattr(value, field.name))
                                  for field in fields(value))
                if (type(item) in (bool, str) or item is None
                    or (type(item) is int and -(2**63) <= item <= 2**63 - 1))}

    def _query_identity(self, role, child):
        row = dict(query_attempted=True, observation=None, identity=None, refusal=None)
        self._identity_rows[role] = row
        census = role in self._census_roles
        self._identity_query_active = True
        try:
            waiter = self._check(role)
            if (waiter.returncode is not None or child.returncode is not None
                    or waiter.raw_result is not None):
                raise Refusal('metadata_identity_original_already_polled')
            if census:
                if not callable(self._census_query):
                    raise Refusal('census_identity_port_unavailable')
                self._census_bound(role, child)
            value = (self._census_query if census else self._metadata_query)(child)
            row['observation'] = self._observation(value)
            self._check(role)
            if (waiter.raw_result is not None or waiter.returncode is not None
                    or child.returncode is not None):
                raise Refusal('metadata_identity_query_changed_wait')
            if census:
                self._census_bound(role, child)
            row['identity'] = (self._validate_census if census else self._validate_identity)(value, child.pid)
        except Exception as exc:
            row['refusal'] = dict(type=type(exc).__name__[:64], reason=str(exc)[:512])
            self._adverse(role, 'metadata_identity_unavailable')
        except BaseException as exc:
            row['refusal'] = dict(type=type(exc).__name__[:64], reason=str(exc)[:512])
            self._identity_interruption = exc
            self._adverse(role, 'metadata_identity_interrupted')
            raise
        finally:
            self._identity_query_active = False
        # A failed or malicious callback cannot authorize a different waiter.
        self._check(role)

    def _original_wait(self, child):
        if self._identity_query_active:
            raise Refusal('metadata_identity_query_reentrant_wait')
        if self._identity_interruption is not None:
            raise self._identity_interruption
        roles = [role for role, binding in self._bindings.items() if binding[1] is child]
        if len(roles) != 1:
            raise Refusal('collector_original_wait_owner')
        role = roles[0]
        if role.startswith('metadata_') and role not in self._identity_rows:
            self._query_identity(role, child)
        return super()._original_wait(child)

    def receipts(self):
        result = super().receipts()
        for role, row in self._identity_rows.items():
            result['roles'][role]['census_identity' if role in self._census_roles else 'metadata_identity'] = deepcopy(row)
        result['metadata_identity_interrupted'] = self._identity_interruption is not None
        return result
