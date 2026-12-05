"""Canonical detached sampler evidence; never a successful lane observation."""
from dataclasses import dataclass
import hashlib
import json
import re

from .held_writer_committed_collector import Binding, _binding, _pairs
from .held_writer_committed_sampler_registry import _pins, _keys, require
from .held_writer_committed_sampler import (
    verify_ordinary, verify_fresh, verify_adverse_ordinary, verify_adverse_fresh, _source_facts,
    _role_observation, _native,
)
from . import held_writer_committed_sample_capture as checkpoint
from .policy import CustodyError
from .pid_trace_host import Refusal
from .pid_trace_kernel import decode as decode_kernel

CAP = 16 * 1024 * 1024
SCHEMA = 'd16-held-sampler-evidence-v1'


@dataclass(frozen=True)
class Decoded:
    disposition: int
    ordinary: object
    fresh: object
    checkpoints: tuple
    sha256: str


def _encode(document):
    try:
        raw = json.dumps(document, sort_keys=True, separators=(',', ':'),
                         ensure_ascii=True, allow_nan=False).encode('ascii')
    except (ValueError, TypeError, RecursionError) as exc:
        raise CustodyError('committed_sampler:encoding') from exc
    require(0 < len(raw) <= CAP, 'file_cap')
    return raw


def _hex(value, writing):
    if writing:
        require(type(value) is bytes and len(value) <= 262144, 'stream_cap')
        return value.hex()
    require(type(value) is str and len(value) <= 524288 and len(value) % 2 == 0
            and re.fullmatch('[0-9a-f]*', value) is not None, 'stream_hex')
    return bytes.fromhex(value)


def _streams(value, writing):
    require(type(value) is dict and len(value) <= 512
            and all(type(k) is str and re.fullmatch(r'metadata_[1-9][0-9]*_(stdout|stderr)', k)
                    for k in value), 'stream_roster')
    return {k: _hex(v, writing) for k, v in value.items()}


def _transcript(value, writing):
    _keys(value, 'operations requests native_records raw_streams')
    require(type(value['requests']) is list and len(value['requests']) <= 256,
            'request_cap')
    result = dict(value, raw_streams=_streams(value['raw_streams'], writing))
    result['requests'] = []
    for row in value['requests']:
        _keys(row, 'serial role operation stage argv input_data status')
        require(type(row['argv']) is (tuple if writing else list), 'request_argv_type')
        result['requests'].append(dict(row, argv=list(row['argv']) if writing else tuple(row['argv']),
            input_data=None if row['input_data'] is None else _hex(row['input_data'], writing)))
    return result


def _source(value, writing):
    require(type(value) is dict and 'retained_originals' in value, 'source_shape')
    roster = value['retained_originals']
    require(type(roster) is (tuple if writing else list), 'source_roster_type')
    return dict(value, retained_originals=list(roster) if writing else tuple(roster))


def _wire_section(value, name, writing):
    _keys(value, 'evidence transcript source' if name == 'ordinary' else
          'evidence raw_streams inputs source')
    result = dict(value, source=_source(value['source'], writing))
    if name == 'ordinary':
        result['transcript'] = _transcript(value['transcript'], writing)
    else:
        result['raw_streams'] = _streams(value['raw_streams'], writing)
        require(type(value['inputs']) is dict and len(value['inputs']) <= 5, 'input_roster')
        result['inputs'] = {k: _hex(v, writing) for k, v in value['inputs'].items()}
    return result


def encode_document(*, binding, disposition, ordinary, fresh, checkpoints):
    return _encode(dict(schema=SCHEMA, binding=_binding(binding), disposition=disposition,
        ordinary=_wire_section(ordinary, 'ordinary', True),
        fresh=_wire_section(fresh, 'fresh', True), checkpoints=checkpoints))


def _samples(samples, transcript, evidence, pins, checkpoint_pins):
    operations = transcript['operations']
    requests = transcript['requests']
    for index, sample in enumerate(samples):
        capture = sample.capture
        low, high = capture['start_ns'], capture['end_ns']
        require(pins.start_ns <= low < high < pins.deadline_ns, 'capture_window')
        require(high <= pins.start_ns + (30 if index == 0 else 60)*1_000_000_000,
                'capture_admission_timing')
        if index:
            require(samples[index-1].capture['end_ns'] < low, 'capture_order')
        ordinals = set(range(index*7+1, index*7+8))
        selected = [row for row in requests if row['operation'] in ordinals]
        require(len(operations) >= (index+1)*7
                and all(operations[ordinal-1]['status'] == 'complete' for ordinal in ordinals)
                and len(selected) == 19
                and all(row['status'] == 'complete' for row in selected), 'sample_complete_commands')
        for row in selected:
            for record in (evidence['records'][row['role']],
                           evidence['originals']['roles'][row['role']]):
                require(all(type(stamp) is int and low <= stamp <= high for stamp in
                        (record['wait_ns'], *record['eof_ns'].values())), 'sample_command_clock')
        for ordinal in ordinals:
            operation = operations[ordinal-1]
            if operation['kind'] == 'role_probe':
                role = dict(dict(pins.roles)[operation['name']])
                calls = [row for row in selected if row['operation'] == ordinal]
                require(len(calls) == 3, 'sample_role_command_count')
                raws = [transcript['raw_streams'][row['role']+'_stdout'] for row in calls]
                _role_observation(decode_kernel(raws[0], role['pid']), raws[1],
                                  decode_kernel(raws[2], role['pid']), role)
                natives = [row for row in transcript['native_records']
                           if row['operation'] == ordinal]
                require(len(natives) == 2, 'sample_native_count')
                for native, stage in zip(natives, ('native_before', 'native_after')):
                    _native(native, ordinal, stage, role, pins)
        for row in transcript['native_records']:
            if row['operation'] in ordinals:
                require(low <= row['observed_ns'] <= high, 'sample_native_clock')
        from .held_writer_sampler import parse_lsof
        lsof = [row for row in selected if row['stage'] == 'lsof']
        require(len(lsof) == 1, 'sample_lsof_count')
        descriptor = parse_lsof(transcript['raw_streams'][lsof[0]['role']+'_stdout'],
                                dict(dict(pins.roles)['writer'])['pid'])
        require(descriptor == capture['stdout_descriptor'], 'checkpoint_lsof_agreement')


def decode(raw, *, binding, pins, checkpoint_pins, settled_status):
    """Verify reopened bytes using only independent attempt, role and ready pins."""
    try:
        require(type(settled_status) is int and settled_status in (80, 81), 'settled_status')
        _pins(pins)
        require(pins.boot == binding.boot and checkpoint_pins['roles'] ==
                {name: dict(role) for name, role in pins.roles},
                'checkpoint_pin_binding')
        require(type(raw) is bytes and 0 < len(raw) <= CAP, 'file_cap')
        document = json.loads(raw.decode('ascii'), object_pairs_hook=_pairs,
            parse_constant=lambda x: (_ for _ in ()).throw(CustodyError('committed_sampler:constant')))
        _keys(document, 'schema binding disposition ordinary fresh checkpoints')
        require(document['schema'] == SCHEMA and document['binding'] == _binding(binding)
                and type(document['disposition']) is int
                and document['disposition'] == settled_status, 'artifact_binding')
        require(_encode(document) == raw, 'canonical_encoding')
        ordinary = _wire_section(document['ordinary'], 'ordinary', False)
        fresh = _wire_section(document['fresh'], 'fresh', False)
        _source_facts(ordinary['source'], 'factory_attempted factory_returned registry_bound')
        _source_facts(fresh['source'], 'gate_attempted provider_used registry_bound')
        values = document['checkpoints']
        require(type(values) is list and len(values) <= 2
                and all(type(v) is str for v in values), 'checkpoint_roster')
        samples = tuple(checkpoint.decode(v.encode('ascii'), pinned=checkpoint_pins) for v in values)
        if settled_status == 80:
            require(len(samples) == 2 and len(ordinary['transcript']['operations']) == 14,
                    'confirmed_two_samples')
            first = verify_ordinary(ordinary['evidence'], ordinary['transcript'], pins=pins)
            second = verify_fresh(fresh['evidence'], fresh['raw_streams'], fresh['inputs'], pins=pins)
            require(ordinary['source'] == dict(factory_attempted=True, factory_returned=True,
                    registry_bound=True, retained_originals=first.originals)
                    and fresh['source'] == dict(gate_attempted=True, provider_used=True,
                    registry_bound=True, retained_originals=second.originals), 'complete_source_facts')
        else:
            first = verify_adverse_ordinary(ordinary['evidence'], ordinary['transcript'],
                                           pins=pins, source=ordinary['source'])
            second = verify_adverse_fresh(fresh['evidence'], fresh['raw_streams'], fresh['inputs'],
                                         pins=pins, source=fresh['source'])
            require(first.namespace != 'ordinary-absent-81', 'active_ordinary_bound')
            require(second.namespace != 'fresh-absent-81', 'active_fresh_bound')
        require(not set(first.originals).intersection(second.originals), 'distinct_original_registries')
        _samples(samples, ordinary['transcript'], ordinary['evidence'], pins, checkpoint_pins)
        return Decoded(settled_status, first, second, samples, hashlib.sha256(raw).hexdigest())
    except (ValueError, TypeError, UnicodeError, RecursionError, KeyError, AttributeError, Refusal) as exc:
        raise CustodyError('committed_sampler:artifact_encoding_or_shape') from exc
