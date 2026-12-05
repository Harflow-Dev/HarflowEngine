"""Pure ordinary/fresh metadata ordering; no sampler or lane authority.

Inputs are detached original evidence plus raw bytes, never a derived Result.
Incomplete registries preserve. Earlier settled-adverse subsets and canonical
sample/archive artifact authentication remain separate integration stages.
"""
import struct

from .held_writer_committed_sampler_registry import (
    Pins, VerifiedRegistry, require, _pins, _keys, _integer, _registry,
)
from .held_writer_sampler import parse_lsof, ROLE_RAW_CAP
from .pid_trace_kernel import argv as kernel_argv, decode as decode_kernel
from .pid_trace_observer import PS
from .pid_trace_observations import parse_census
from .pid_trace_host import Refusal
from .policy import CustodyError


def _role_observation(first, ps_raw, last, expected):
    rows = [row for row in parse_census(ps_raw) if row['pid'] == expected['pid']]
    keys = ('pid', 'parent', 'uid', 'start_seconds', 'start_microseconds', 'boot')
    require(all(first[k] == last[k] for k in keys) and len(rows) == 1
            and rows[0]['ppid'] == first['parent'] and rows[0]['uid'] == first['uid']
            and rows[0]['comm'] == expected['executable'], 'role_bookends')
    require(first['pid'] == expected['pid'] and first['parent'] == expected['ppid']
            and first['uid'] == expected['uid'] and first['boot'] == expected['boot']
            and first['start_seconds'] == expected['start_seconds']
            and first['start_microseconds'] == expected['start_microseconds'], 'expected_role_identity')


def _native(record, operation, stage, role, pins):
    _keys(record, 'operation stage pid pgid session observed_ns')
    require(type(record['operation']) is int and record['operation'] == operation
            and record['stage'] == stage and type(record['pid']) is int
            and record['pid'] == role['pid'] and type(record['pgid']) is int
            and type(record['session']) is int and record['pgid'] == role['pgid']
            and record['session'] == role['session'], 'native_role_scope')
    _integer(record['observed_ns'], pins.start_ns, pins.deadline_ns-1)


def verify_ordinary(evidence, transcript, *, pins):
    """Verify complete ordinary calls, including each own native/PS association."""
    supervisor, roles = _pins(pins)
    _keys(transcript, 'operations requests native_records raw_streams')
    operations, requests, natives = (transcript[k] for k in ('operations', 'requests', 'native_records'))
    require(type(operations) is list and 0 < len(operations) <= 256
            and type(requests) is list and len(requests) <= 256
            and type(natives) is list and len(natives) <= 512, 'transcript_caps')
    require(len(operations) in (7, 14), 'full_sample_operation_count')
    sample_scopes(transcript, pins=pins, sample_count=len(operations)//7)
    commands, scope = [], []
    for ordinal, operation in enumerate(operations, 1):
        kind = operation.get('kind') if type(operation) is dict else None
        if kind == 'role_probe':
            _keys(operation, 'ordinal kind status name pid')
            name = operation['name']
            require(type(name) is str and name in roles and type(operation['pid']) is int
                    and operation['pid'] == roles[name]['pid'], 'operation_role')
            pid = roles[name]['pid']
            selected = ((tuple(kernel_argv(pins.kernel_reader)), (str(pid)+'\n').encode('ascii'), 'kernel_before'),
                        (PS, None, 'ps'),
                        (tuple(kernel_argv(pins.kernel_reader)), (str(pid)+'\n').encode('ascii'), 'kernel_after'))
        else:
            _keys(operation, 'ordinal kind status')
            require(kind == 'metadata', 'no_ordinary_boot_probe')
            name, selected = None, ((pins.lsof_argv, None, 'lsof'),)
        require(type(operation['ordinal']) is int and operation['ordinal'] == ordinal
                and operation['status'] == 'complete', 'complete_operation')
        scope.append((ordinal, name, len(commands), len(selected)))
        for argv, request, stage in selected:
            index = len(commands)
            require(index < len(requests), 'missing_request')
            row = requests[index]
            _keys(row, 'serial role operation stage argv input_data status')
            require(type(row['serial']) is int and row['serial'] == index+1
                    and row['role'] == 'metadata_'+str(index+1)
                    and type(row['operation']) is int and row['operation'] == ordinal
                    and row['stage'] == stage and type(row['argv']) is tuple
                    and row['argv'] == argv and row['input_data'] == request
                    and (request is None or type(row['input_data']) is bytes)
                    and row['status'] == 'complete', 'complete_request_association')
            commands.append((argv, request))
    require(len(commands) == len(requests), 'no_unused_requests')
    try:
        originals = _registry(evidence, transcript['raw_streams'], tuple(commands), pins, supervisor)
        observations, native_cursor = [], 0
        for ordinal, name, start, count in scope:
            data = originals[start:start+count]
            if name is None:
                descriptor = parse_lsof(data[0][2], roles['writer']['pid'])
                require(descriptor['path'] == pins.lsof_argv[-1], 'lsof_expected_path')
                observations.append(('lsof', tuple(sorted(descriptor.items()))))
                continue
            role = roles[name]
            first, last = (decode_kernel(data[i][2], role['pid']) for i in (0, 2))
            _role_observation(first, data[1][2], last, role)
            require(native_cursor+2 <= len(natives), 'missing_native_pair')
            for offset, stage in enumerate(('native_before', 'native_after')):
                _native(natives[native_cursor+offset], ordinal, stage, role, pins)
            require(natives[native_cursor]['observed_ns'] <= natives[native_cursor+1]['observed_ns'],
                    'native_pair_order')
            _native_order(evidence['records'], start, natives[native_cursor:native_cursor+2])
            native_cursor += 2
            raw = b''.join(struct.pack('>I', len(row[2])) for row in data)+b''.join(row[2] for row in data)
            require(len(raw) <= ROLE_RAW_CAP, 'role_archive_cap')
            observations.append(('role', name, raw))
        require(native_cursor == len(natives), 'no_unused_native_records')
    except Refusal as exc:
        raise CustodyError('committed_sampler:parser_refusal') from exc
    return VerifiedRegistry('ordinary', len(originals), tuple(row[0] for row in originals), tuple(observations))


def verify_fresh(evidence, raw_streams, inputs, *, pins):
    """Verify the exact separate writer/supervisor five-command admission."""
    supervisor, roles = _pins(pins)
    writer = roles['writer']
    subjects = (writer, supervisor)
    phases = (writer, supervisor, None, writer, supervisor)
    kernel = tuple(kernel_argv(pins.kernel_reader))
    commands = tuple((PS, None) if subject is None else
                     (kernel, (str(subject['pid'])+'\n').encode('ascii')) for subject in phases)
    expected_inputs = {'metadata_'+str(i+1): request for i, (_, request) in enumerate(commands)
                       if request is not None}
    require(type(inputs) is dict and inputs == expected_inputs
            and all(type(value) is bytes for value in inputs.values()), 'fresh_exact_inputs')
    try:
        originals = _registry(evidence, raw_streams, commands, pins, supervisor)
        for subject, before, after in zip(subjects, (0, 1), (3, 4)):
            first, last = (decode_kernel(originals[i][2], subject['pid']) for i in (before, after))
            _role_observation(first, originals[2][2], last, subject)
    except Refusal as exc:
        raise CustodyError('committed_sampler:parser_refusal') from exc
    return VerifiedRegistry('fresh', 5, tuple(row[0] for row in originals),
                            tuple(('subject', subject['pid']) for subject in subjects))


def _native_order(records, first_index, natives):
    rows = [records['metadata_'+str(first_index+i+1)] for i in range(3)]
    before, after = (row['observed_ns'] for row in natives)
    terminal = lambda row: max(row['wait_ns'], *row['eof_ns'].values())
    earliest = lambda row: min(row['wait_ns'], *row['eof_ns'].values())
    require(terminal(rows[0]) <= before <= earliest(rows[1])
            and terminal(rows[1]) <= after <= earliest(rows[2]), 'native_request_order')


def sample_scopes(transcript, *, pins, sample_count):
    """Check full sample operation ordering; archive/keeper proof is separate."""
    _, roles = _pins(pins)
    _integer(sample_count, 1, 2)
    _keys(transcript, 'operations requests native_records raw_streams')
    operations = transcript['operations']
    require(type(operations) is list and len(operations) == sample_count*7,
            'full_sample_operation_count')
    names = tuple(name for name, _ in pins.roles)
    result = []
    for sample in range(sample_count):
        expected = tuple(('role_probe', name) for name in names)+(('metadata', None),)+tuple(
            ('role_probe', name) for name in names)
        for offset, (kind, name) in enumerate(expected):
            index = sample*7+offset
            operation = operations[index]
            _keys(operation, 'ordinal kind status' if name is None
                  else 'ordinal kind status name pid')
            require(operation['kind'] == kind and type(operation['ordinal']) is int
                    and operation['ordinal'] == index+1 and operation['status'] == 'complete'
                    and (name is None or (operation['name'] == name
                        and type(operation['pid']) is int and operation['pid'] == roles[name]['pid'])),
                    'sample_operation_order')
            result.append((sample+1, 'before' if offset < 3 else
                           ('lsof' if offset == 3 else 'after'), name, index+1))
    return tuple(result)


def _source_facts(source, names):
    _keys(source, names + ' retained_originals')
    for name in names.split():
        require(type(source[name]) is bool, 'source_fact_type')
    roster = source['retained_originals']
    require(type(roster) is tuple and len(roster) <= 256
            and all(type(pid) is int and 1 < pid <= 2**31-1 for pid in roster)
            and len(set(roster)) == len(roster), 'retained_original_roster')
    return roster


def _empty_transcript(transcript):
    _keys(transcript, 'operations requests native_records raw_streams')
    require(transcript == dict(operations=[], requests=[], native_records=[], raw_streams={}),
            'positive_empty_transcript')


def verify_adverse_fresh(evidence, raw_streams, inputs, *, pins, source):
    """81-only custody facts; producer facts require future authentication.

    A used fresh provider requires the complete five-command proof. Its actual
    probe marks semantic refusals blocked, so partial or semantically refused
    fresh probes preserve rather than becoming an adverse settled subset.
    """
    _pins(pins)
    roster = _source_facts(source, 'gate_attempted provider_used registry_bound')
    if not source['gate_attempted'] and source['registry_bound']:
        require(not source['provider_used'] and roster == ()
                and type(inputs) is dict and inputs == {}, 'fresh_bound_unused')
        supervisor, _ = _pins(pins)
        originals = _registry(evidence, raw_streams, (), pins, supervisor, allow_empty=True)
        require(originals == (), 'fresh_bound_unused_roster')
        return VerifiedRegistry('fresh-bound-unused-81', 0, (), ())
    if not source['gate_attempted']:
        require(not source['provider_used'] and not source['registry_bound']
                and roster == () and evidence is None
                and type(raw_streams) is dict and raw_streams == {}
                and type(inputs) is dict and inputs == {}, 'fresh_positive_no_attempt')
        return VerifiedRegistry('fresh-absent-81', 0, (), ())
    require(source['provider_used'] and source['registry_bound'], 'fresh_partial_attempt_preserve')
    result = verify_fresh(evidence, raw_streams, inputs, pins=pins)
    require(roster == result.originals, 'fresh_retained_roster')
    return VerifiedRegistry('fresh-present-81', result.serial_count, result.originals,
                            result.observations)


def verify_adverse_ordinary(evidence, transcript, *, pins, source):
    """Verify complete custody of an ordered ordinary prefix for 81 only.

    Semantic role/lsof success is deliberately not asserted. Each acquired
    command still requires independent original identity, zero wait and EOF.
    Source facts must come from the original producer, never a lane proof.
    """
    supervisor, roles = _pins(pins)
    roster = _source_facts(source, 'factory_attempted factory_returned registry_bound')
    if not source['factory_attempted']:
        require(not source['factory_returned'] and not source['registry_bound']
                and roster == () and evidence is None, 'ordinary_positive_no_attempt')
        _empty_transcript(transcript)
        return VerifiedRegistry('ordinary-absent-81', 0, (), ())
    require(source['factory_returned'] and source['registry_bound'], 'ordinary_unbound_preserve')
    _keys(transcript, 'operations requests native_records raw_streams')
    operations, requests, natives = (transcript[k] for k in ('operations', 'requests', 'native_records'))
    require(type(operations) is list and len(operations) <= 14
            and type(requests) is list and len(requests) <= 256
            and type(natives) is list and len(natives) <= 512
            and all(type(row) is dict for row in operations+requests+natives),
            'adverse_transcript_caps')
    names = tuple(name for name, _ in pins.roles)
    sample = tuple(('role_probe', name) for name in names)+(('metadata', None),)+tuple(
        ('role_probe', name) for name in names)
    commands, request_cursor, native_cursor = [], 0, 0
    native_links = []
    kernel = tuple(kernel_argv(pins.kernel_reader))
    for index, operation in enumerate(operations):
        kind, name = sample[index % 7]
        _keys(operation, 'ordinal kind status' if name is None else 'ordinal kind status name pid')
        ordinal = index+1
        require(type(operation['ordinal']) is int and operation['ordinal'] == ordinal
                and operation['kind'] == kind
                and operation['status'] in ('complete', 'uncertain')
                and (operation['status'] == 'complete' or index == len(operations)-1),
                'ordinary_operation_prefix')
        if name is None:
            selected = ((pins.lsof_argv, None, 'lsof'),)
        else:
            role = roles[name]
            require(operation['name'] == name and type(operation['pid']) is int
                    and operation['pid'] == role['pid'], 'ordinary_prefix_role')
            selected = ((kernel, (str(role['pid'])+'\n').encode('ascii'), 'kernel_before'),
                        (PS, None, 'ps'),
                        (kernel, (str(role['pid'])+'\n').encode('ascii'), 'kernel_after'))
        acquired, reached, no_start = 0, 0, False
        command_start = len(commands)
        for argv, data, stage in selected:
            if request_cursor == len(requests) or requests[request_cursor].get('operation') != ordinal:
                break
            row = requests[request_cursor]
            _keys(row, 'serial role operation stage argv input_data status')
            require(type(row['operation']) is int and row['operation'] == ordinal
                    and row['stage'] == stage and type(row['argv']) is tuple
                    and row['argv'] == argv and row['input_data'] == data
                    and (data is None or type(row['input_data']) is bytes), 'adverse_request_scope')
            require(not no_start, 'no_request_after_no_start')
            if row['status'] == 'not_started':
                require(row['serial'] is None and row['role'] is None, 'no_start_null_serial')
                no_start = True
            else:
                require(row['status'] in ('complete', 'uncertain')
                        and type(row['serial']) is int and row['serial'] == len(commands)+1
                        and row['role'] == 'metadata_'+str(len(commands)+1), 'adverse_actual_serial')
                require(row['status'] == 'complete' or request_cursor == len(requests)-1,
                        'uncertain_request_is_terminal')
                commands.append((argv, data))
                acquired += 1
            reached += 1
            request_cursor += 1
        complete = operation['status'] == 'complete'
        require(not complete or (reached == len(selected) and not no_start
                and all(row['status'] == 'complete' for row in
                        requests[request_cursor-reached:request_cursor])), 'complete_prefix_operation')
        if name is not None:
            count = 0
            while native_cursor < len(natives) and natives[native_cursor].get('operation') == ordinal:
                native = natives[native_cursor]
                require(count < 2, 'native_prefix_count')
                _keys(native, 'operation stage pid pgid session observed_ns')
                require(type(native['operation']) is int and native['operation'] == ordinal
                        and native['stage'] == ('native_before', 'native_after')[count]
                        and type(native['pid']) is int and native['pid'] == role['pid'], 'native_prefix_scope')
                for key in ('pgid', 'session'):
                    _integer(native[key], 1, 2**31-1)
                _integer(native['observed_ns'], pins.start_ns, pins.deadline_ns-1)
                # Native observations only follow the corresponding acquired command.
                require(acquired >= count+1, 'native_prefix_request')
                native_links.append((native, command_start+count,
                    command_start+count+1 if acquired > count+1 else None))
                count += 1
                native_cursor += 1
            require(count >= max(0, reached-1), 'native_prefix_missing')
            require(not complete or count == 2, 'complete_native_pair')
    require(request_cursor == len(requests) and native_cursor == len(natives), 'adverse_no_leftovers')
    originals = _registry(evidence, transcript['raw_streams'], tuple(commands), pins,
                          supervisor, allow_empty=True)
    for native, preceding, following in native_links:
        records = evidence['records']
        before = records['metadata_'+str(preceding+1)]
        stamp = native['observed_ns']
        require(max(before['wait_ns'], *before['eof_ns'].values()) <= stamp,
                'native_prefix_after_request')
        if following is not None:
            after = records['metadata_'+str(following+1)]
            require(stamp <= min(after['wait_ns'], *after['eof_ns'].values()),
                    'native_prefix_before_request')
    actual = tuple(row[0] for row in originals)
    require(roster == actual, 'ordinary_retained_roster')
    return VerifiedRegistry('ordinary-prefix-81', len(originals), actual, ())
