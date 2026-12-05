"""Closed verification of detached complete owned-metadata registries.

No source acquisition or sampler disposition is selected by these pure checks.
"""
from dataclasses import dataclass
import hashlib

from .held_writer_checkpoint import _role
from .held_writer_committed_collector_capture import _custody
from .held_writer_owned_metadata_identity import (
    CensusObservation, MetadataKernelObservation, OwnedMetadataIdentityTransport,
)
from .pid_trace_observer import PS
from .policy import CustodyError


@dataclass(frozen=True)
class Pins:
    kernel_reader: str
    supervisor: tuple
    roles: tuple
    boot: str
    start_ns: int
    deadline_ns: int
    lsof_argv: tuple


@dataclass(frozen=True)
class VerifiedRegistry:
    """Namespace-specific parsed facts; no sampler or lane disposition."""
    namespace: str
    serial_count: int
    originals: tuple
    observations: tuple


@dataclass(frozen=True)
class _IdentityScope:
    _identity_parent: int
    _identity_boot: str
    _identity_uid: int = 503
    _prereap_kind: str = 'bsdinfo-prereap'


def require(value, reason):
    if not value:
        raise CustodyError('committed_sampler:' + reason)


def _keys(value, names):
    require(type(value) is dict and set(value) == set(names.split()), 'exact_keys')


def _integer(value, low=0, high=2**63-1):
    require(type(value) is int and low <= value <= high, 'integer')
    return value


def _frozen_role(value):
    require(type(value) is tuple and all(type(p) is tuple and len(p) == 2
            and type(p[0]) is str for p in value) and len(dict(value)) == len(value),
            'immutable_role_pin')
    row = dict(value)
    _role(row)
    require(row['uid'] == 503 and all(type(row[name]) is int
            and 0 < row[name] <= 2**31-1 for name in ('ppid', 'pgid', 'session')),
            'role_uid_topology')
    return row


def _pins(pins):
    require(type(pins) is Pins and type(pins.kernel_reader) is str
            and pins.kernel_reader.startswith('/') and '\x00' not in pins.kernel_reader
            and all(part not in ('', '.', '..') for part in pins.kernel_reader[1:].split('/')),
            'independent_pins')
    _integer(pins.start_ns, 1)
    _integer(pins.deadline_ns, pins.start_ns+1)
    supervisor = _frozen_role(pins.supervisor)
    require(type(pins.roles) is tuple and len(pins.roles) == 3
            and all(type(p) is tuple and len(p) == 2 and type(p[0]) is str
                    for p in pins.roles) and len(dict(pins.roles)) == 3
            and set(dict(pins.roles)) == {'writer', 'owner', 'fake'}, 'ordered_role_pins')
    roles = {name: _frozen_role(row) for name, row in pins.roles}
    require(all(row['boot'] == pins.boot for row in [supervisor, *roles.values()])
            and len({row['pid'] for row in [supervisor, *roles.values()]}) == 4,
            'distinct_boot_roles')
    require(type(pins.lsof_argv) is tuple and len(pins.lsof_argv) == 8
            and all(type(v) is str for v in pins.lsof_argv)
            and pins.lsof_argv[:7] == ('/usr/sbin/lsof', '-a', '-p',
                str(roles['writer']['pid']), '-F0pfaDin', '-nP', '--')
            and pins.lsof_argv[7].startswith('/')
            and all(part not in ('', '.', '..') for part in pins.lsof_argv[7][1:].split('/'))
            and '\x00' not in pins.lsof_argv[7], 'fixed_lsof_argv')
    return supervisor, roles


def _identity(value, pid, census, pins, supervisor):
    _keys(value, 'query_attempted observation identity refusal')
    require(value['query_attempted'] is True and value['refusal'] is None
            and type(value['observation']) is dict and value['observation'] == value['identity'],
            'original_identity')
    observed = value['observation']
    scope = _IdentityScope(supervisor['pid'], pins.boot)
    if census:
        _keys(observed, 'pid parent_pid real_uid effective_uid boot birth_sec birth_usec kind status')
        result = OwnedMetadataIdentityTransport._validate_census(
            scope, CensusObservation(**observed), pid)
    else:
        _keys(observed, 'pid parent_pid uid boot birth_sec birth_usec kind status')
        result = OwnedMetadataIdentityTransport._validate_identity(
            scope, MetadataKernelObservation(**observed), pid)
    require(result == value['identity'], 'identity_validator_agreement')


def _record(row):
    _keys(row, 'pid argv wait wait_ns eof eof_ns')
    result = dict(row)
    require(type(row['argv']) in (tuple, list), 'record_argv')
    result['argv'] = list(row['argv'])
    return result


def _original(value):
    names = ('pid argv raw_wait returncode wait_ns eof eof_ns uncertainty').split()
    result = {name: value[name] for name in names}
    require(type(result['argv']) in (tuple, list)
            and type(result['raw_wait']) in (tuple, list), 'original_tuple_fields')
    result['argv'], result['raw_wait'] = list(result['argv']), list(result['raw_wait'])
    return result


def _acquisition(value, record, original, argv):
    _keys(value, 'argv acquired wrapped error native_raw native_status raw_pid native_error native_refusal refusal_recorder_error')
    require(type(value['argv']) in (tuple, list) and tuple(value['argv']) == argv
            and value['acquired'] is True and value['wrapped'] is True
            and all(value[k] is None for k in
                ('error', 'native_error', 'native_refusal', 'refusal_recorder_error'))
            and type(value['raw_pid']) is int and value['raw_pid'] == record['pid']
            and type(value['native_raw']) in (tuple, list)
            and len(value['native_raw']) == 2
            and all(type(v) is int for v in value['native_raw'])
            and list(value['native_raw']) == original['raw_wait']
            and type(value['native_status']) is int and value['native_status'] == 0,
            'complete_acquisition')


def _registry(evidence, raw, commands, pins, supervisor, *, allow_empty=False):
    _keys(evidence, 'blocked records raw_ids lengths sha256 wait_uncertain loss acquisitions originals interrupted')
    require(evidence['blocked'] is False and evidence['interrupted'] is False
            and evidence['wait_uncertain'] == {} and evidence['loss'] is None,
            'known_registry_custody')
    originals = evidence['originals']
    _keys(originals, 'acquisition_unknown roles loss wait_uncertain metadata_identity_interrupted')
    require(originals['acquisition_unknown'] is False and originals['loss'] is None
            and originals['wait_uncertain'] == {}
            and originals['metadata_identity_interrupted'] is False, 'known_original_custody')
    require(type(commands) is tuple and (0 if allow_empty else 1) <= len(commands) <= 256, 'command_count')
    roles = ['metadata_'+str(i) for i in range(1, len(commands)+1)]
    require(type(evidence['records']) is dict and type(originals['roles']) is dict
            and set(evidence['records']) == set(originals['roles']) == set(roles)
            and evidence['raw_ids'] == sorted(roles), 'exact_serial_roster')
    stream_keys = {role+'_'+suffix for role in roles for suffix in ('stdout', 'stderr')}
    require(type(raw) is dict and set(raw) == stream_keys
            and type(evidence['lengths']) is dict and type(evidence['sha256']) is dict
            and set(evidence['lengths']) == set(evidence['sha256']) == stream_keys,
            'exact_raw_roster')
    require(type(evidence['acquisitions']) is list and len(evidence['acquisitions']) == len(roles),
            'exact_acquisition_count')
    result, seen = [], set()
    previous_terminal = None
    for index, (role, command) in enumerate(zip(roles, commands)):
        argv, request = command
        row, original = _record(evidence['records'][role]), originals['roles'][role]
        identity_name = 'census_identity' if argv == PS else 'metadata_identity'
        _keys(original, 'pid argv raw_wait returncode wait_ns eof eof_ns uncertainty '+identity_name)
        require(type(original['pid']) is int, 'original_pid_type')
        original_row = _original(original)
        pid, status = _custody(row, original_row, argv, pins.start_ns, pins.deadline_ns)
        require(pid not in seen and status == 0, 'unique_success_original')
        # Commands are serial originals, not an unordered bag of valid receipts.
        earliest = min(row['wait_ns'], *row['eof_ns'].values(),
                       original_row['wait_ns'], *original_row['eof_ns'].values())
        terminal = max(row['wait_ns'], *row['eof_ns'].values(),
                       original_row['wait_ns'], *original_row['eof_ns'].values())
        require(previous_terminal is None or previous_terminal <= earliest,
                'serial_original_chronology')
        previous_terminal = terminal
        seen.add(pid)
        _acquisition(evidence['acquisitions'][index], row, original_row, argv)
        _identity(original[identity_name], pid, argv == PS, pins, supervisor)
        streams = {}
        for suffix, cap in (('stdout', 262144), ('stderr', 4096)):
            key = role+'_'+suffix
            value = raw[key]
            require(type(value) is bytes and len(value) <= cap
                    and type(evidence['lengths'][key]) is int
                    and evidence['lengths'][key] == len(value)
                    and type(evidence['sha256'][key]) is str
                    and evidence['sha256'][key] == hashlib.sha256(value).hexdigest(),
                    'raw_integrity')
            streams[suffix] = value
        require(streams['stderr'] == b'', 'raw_stderr')
        result.append((pid, request, streams['stdout']))
    return tuple(result)
