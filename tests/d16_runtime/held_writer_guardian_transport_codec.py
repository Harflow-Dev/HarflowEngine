"""Pure canonical original-guardian transport consistency codec; no authority or I/O."""
import hashlib
import json
import posixpath
import re

from .held_guardian_keeper import READY, FINAL
from .held_writer_owner_session import KernelIdentity, lane_process_identity

MAX_BYTES = 196608
SCHEMA = 'd16-held-guardian-transport-v1'
FAULTS = frozenset(('clock_invalid early_close close_error close_timing_unknown '
    'close_started_late close_completed_late internal_gate_could_expire_first '
    'stop_error no_ready lifetime_exceeded ready_invalid early_final malformed '
    'stdout_overflow stderr_overflow line_overflow stdout_read_error stderr_read_error '
    'stdout_read_invalid stderr_read_invalid partial_frame_eof missing_final '
    'early_output_eof setup_failure wait_invalid scheduler_error before_clock_error '
    'after_clock_error before_clock_invalid after_clock_invalid wait_clock_reversed').split())
DIAGNOSTIC = frozenset(('early_close close_error close_timing_unknown close_started_late '
    'close_completed_late internal_gate_could_expire_first stop_error lifetime_exceeded '
    'setup_failure').split())
REFUSALS = frozenset(('native_error malformed_reply malformed_fields wrong_pid '
                      'status_range decode returncode').split())


class CodecError(ValueError):
    """Malformed or inconsistent receipt, never permission to release custody."""


def _need(ok, reason):
    if not ok:
        raise CodecError(reason)


def _shape(value, keys):
    _need(type(value) is dict and set(value) == set(keys.split()), 'shape')


def _int(value, low=0, high=2**63 - 1, nullable=False):
    _need((nullable and value is None) or
          (type(value) is int and low <= value <= high), 'integer')


def _ascii(value, cap):
    _need(type(value) is str and 0 < len(value) <= cap and
          all(32 <= ord(c) < 127 for c in value), 'ascii')


def _hex(value, length, nullable=False):
    _need((nullable and value is None) or (type(value) is str and
          re.fullmatch('[0-9a-f]{' + str(length) + '}', value) is not None), 'hex')


def _identity(value, boot):
    _shape(value, 'pid parent uid boot start_seconds start_microseconds executable')
    for key in ('pid', 'parent'):
        _int(value[key], 1, 2**31 - 1)
    _need(type(value['uid']) is int and value['uid'] == 503, 'uid')
    _need(type(value['boot']) is str and value['boot'] == boot, 'boot')
    _int(value['start_seconds'])
    _int(value['start_microseconds'], 0, 999999)
    path = value['executable']
    _ascii(path, 1024)
    _need(path.startswith('/') and not path.startswith('//') and
          posixpath.normpath(path) == path, 'executable')
    lane_process_identity(KernelIdentity(**{k: value[k] for k in
        ('pid', 'parent', 'uid', 'start_seconds', 'start_microseconds', 'boot')}))


def _base_binding_values(doc):
    for key in ('packet', 'claim_sha256'):
        _hex(doc[key], 64)
    for key in ('attempt', 'lane_nonce', 'case_nonce'):
        _hex(doc[key], 32)
    _need(doc['lane_nonce'] != doc['case_nonce'], 'distinct_nonces')
    _ascii(doc['clock_domain'], 128)
    _shape(doc['recorder'], 'device inode uid mode')
    for key in ('device', 'inode'):
        _int(doc['recorder'][key], 1)
    _need(type(doc['recorder']['uid']) is int and doc['recorder']['uid'] == 503 and
          type(doc['recorder']['mode']) is int and doc['recorder']['mode'] == 0o40700, 'recorder')


def _binding_values(doc, boot):
    _base_binding_values(doc)
    for role in ('inner', 'guardian'):
        _identity(doc[role], boot)
    _need(doc['guardian']['parent'] == doc['inner']['pid'] and
          doc['guardian']['pid'] != doc['inner']['pid'], 'parent')


def _bindings(doc, expected):
    _shape(expected, 'packet attempt lane_nonce case_nonce claim_sha256 recorder inner guardian boot clock_domain')
    _need(type(expected['boot']) is str and re.fullmatch(
        '[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}', expected['boot']) is not None, 'registered_boot')
    _binding_values(expected, expected['boot'])
    _binding_values(doc, expected['boot'])
    for key in expected.keys() - {'boot'}:
        _need(doc[key] == expected[key], 'expected_' + key)


def _late_bindings(expected):
    """Validate independent enrollment context without inventing an actor."""
    _shape(expected, 'packet attempt lane_nonce case_nonce claim_sha256 recorder inner boot clock_domain')
    _need(type(expected['boot']) is str and re.fullmatch(
        '[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}', expected['boot']) is not None, 'registered_boot')
    _base_binding_values(expected)
    _identity(expected['inner'], expected['boot'])


def _streams(doc):
    _shape(doc['streams'], 'stdout stderr')
    result = {}
    for name, cap in (('stdout', 16384), ('stderr', 65536)):
        row = doc['streams'][name]
        _shape(row, 'bytes_hex sha256 eof eof_ns')
        raw = row['bytes_hex']
        _need(type(raw) is str and len(raw) <= cap * 2 and
              re.fullmatch('(?:[0-9a-f]{2})*', raw) is not None, 'stream_hex')
        result[name] = bytes.fromhex(raw)
        _hex(row['sha256'], 64)
        _need(row['sha256'] == hashlib.sha256(result[name]).hexdigest(), 'stream_hash')
        _need(type(row['eof']) is bool, 'eof')
        _int(row['eof_ns'], nullable=True)
        _need(row['eof'] or row['eof_ns'] is None, 'unobserved_eof')
    return result


def _frames(doc, stdout):
    frames = doc['frames']
    _shape(frames, 'ready_ns ready_received_ns final_received_ns ready_sha256 final_sha256')
    _shape(doc['files'], 'ready_sha256 final_sha256 retained_sha256')
    for value in doc['files'].values():
        _hex(value, 64, nullable=True)
    for key in ('ready_ns', 'ready_received_ns', 'final_received_ns'):
        _int(frames[key], nullable=True)
    found = {'ready': None, 'final': None}
    for raw in stdout.split(b'\n')[:-1]:
        line = raw + b'\n'
        if len(line) > 256:
            continue
        ready, final = READY.fullmatch(line), FINAL.fullmatch(line)
        if (ready and ready[1].decode() == doc['case_nonce'] and
                found['ready'] is None and found['final'] is None):
            found['ready'] = (line, ready)
        elif final and final[1].decode() == doc['case_nonce'] and found['final'] is None:
            found['final'] = (line, final)
    for name, captured in found.items():
        digest = frames[name + '_sha256']
        _hex(digest, 64, nullable=True)
        observed = frames[name + '_received_ns']
        if captured is None:
            _need(digest is None and observed is None, 'missing_frame')
            if name == 'ready':
                _need(frames['ready_ns'] is None, 'missing_ready_time')
            continue
        line, match = captured
        _need(digest == hashlib.sha256(line).hexdigest(), 'frame_hash')
        embedded = match[3] if name == 'ready' else match[2]
        artifact = doc['files'][name + '_sha256']
        _need(artifact is None or embedded.decode() == artifact, 'artifact_hash')
        if name == 'ready':
            _need((frames['ready_ns'] is None) == (observed is None), 'ready_time_pair')
            _need(frames['ready_ns'] is None or frames['ready_ns'] == int(match[2]),
                  'ready_time')
    return bool(found['ready'] and found['final'] and stdout ==
                found['ready'][0] + found['final'][0])


def _wait(doc):
    wait = doc['wait']
    _shape(wait, 'pid raw_status exit_code before_ns after_ns refusal')
    for key in ('pid', 'raw_status'):
        _int(wait[key], -(2**63), nullable=True)
    _need((wait['pid'] is None) == (wait['raw_status'] is None), 'wait_pair')
    _need(wait['pid'] is None or wait['pid'] == doc['guardian']['pid'], 'wait_pid')
    for key in ('before_ns', 'after_ns'):
        _int(wait[key], nullable=True)
    _int(wait['exit_code'], -127, 255, nullable=True)
    refusal = wait['refusal']
    if refusal is None:
        raw, code = wait['raw_status'], wait['exit_code']
        exited = (raw is not None and 0 <= raw <= 65535 and raw & 255 == 0
                  and code == raw >> 8)
        signaled = (raw is not None and 0 <= raw <= 255 and
                    0 < raw & 127 < 32 and code == -(raw & 127))
        _need(code is None or exited or signaled, 'decoded_exit')
        return
    _shape(refusal, 'category error_type errno pid status matching_reap')
    _need(type(refusal['category']) is str and refusal['category'] in REFUSALS, 'refusal_category')
    if refusal['error_type'] is not None:
        _ascii(refusal['error_type'], 64)
    for key in ('errno', 'pid', 'status'):
        _int(refusal[key], -(2**63), nullable=True)
    _need(type(refusal['matching_reap']) is bool and wait['exit_code'] is None, 'refusal')
    if refusal['matching_reap']:
        _need(refusal['pid'] == doc['guardian']['pid'], 'matching_refusal_pid')
        _need((wait['pid'], wait['raw_status']) ==
              ((refusal['pid'], refusal['status']) if refusal['status'] is not None
               else (None, None)), 'matching_refusal_tuple')
    else:
        _need(wait['pid'] is None, 'unmatched_refusal_tuple')
    if refusal['category'] == 'wrong_pid':
        _need(not refusal['matching_reap'] and refusal['pid'] is not None and
              refusal['pid'] != doc['guardian']['pid'], 'wrong_pid')


def _eligible(doc, complete):
    _need(type(doc['eligible']) is bool, 'eligible_boolean')
    if not doc['eligible']:
        return
    wait, frames, spawn = doc['wait'], doc['frames'], doc['spawn']
    out, err = doc['streams']['stdout'], doc['streams']['stderr']
    _need(complete and not set(doc['faults']) - DIAGNOSTIC and
          wait['refusal'] is None and wait['pid'] == doc['guardian']['pid'] and
          wait['raw_status'] in (0, 76 << 8) and
          wait['exit_code'] == wait['raw_status'] >> 8 and
          out['eof'] and err['eof'] and
          all(v is not None for v in doc['files'].values()), 'positive_facts')
    times = (spawn['before_ns'], spawn['after_ns'], frames['ready_ns'],
             frames['ready_received_ns'], frames['final_received_ns'],
             out['eof_ns'], err['eof_ns'], wait['before_ns'], wait['after_ns'])
    _need(all(v is not None for v in times), 'positive_times')
    before, after, ready, received, final, stdout, stderr, lower, upper = times
    _need(before <= after <= received and before <= ready <= received <= final <= stdout
          and after <= stderr and max(stdout, stderr) < lower <= upper, 'time_order')


def _validate(doc, expected):
    _shape(doc, 'schema packet attempt lane_nonce case_nonce claim_sha256 recorder inner guardian clock_domain spawn streams frames wait faults files eligible')
    _need(doc['schema'] == SCHEMA, 'schema')
    _bindings(doc, expected)
    _shape(doc['spawn'], 'before_ns after_ns')
    for value in doc['spawn'].values():
        _int(value, nullable=True)
    faults = doc['faults']
    _need(type(faults) is list and len(faults) <= 31 and
          all(type(v) is str and v in FAULTS for v in faults) and
          faults == sorted(set(faults)), 'faults')
    streams = _streams(doc)
    complete = _frames(doc, streams['stdout'])
    _wait(doc)
    _eligible(doc, complete)


def _pairs(pairs):
    result = {}
    for key, value in pairs:
        _need(key not in result, 'duplicate_key')
        result[key] = value
    return result


def _dump(doc):
    return json.dumps(doc, sort_keys=True, separators=(',', ':'), ensure_ascii=True,
                      allow_nan=False).encode('ascii')


def decode(raw: bytes, *, expected: dict) -> dict:
    """Check canonical bytes and consistency with independently supplied expectations."""
    _need(type(raw) is bytes and 0 < len(raw) <= MAX_BYTES, 'size')
    try:
        doc = json.loads(raw.decode('ascii'), object_pairs_hook=_pairs,
                         parse_float=lambda _: (_ for _ in ()).throw(CodecError('float')),
                         parse_constant=lambda _: (_ for _ in ()).throw(CodecError('constant')))
        _validate(doc, expected)
        _need(_dump(doc) == raw, 'canonical')
        return doc
    except (ValueError, TypeError, UnicodeError, RecursionError, OverflowError) as exc:
        raise CodecError(str(exc)) from exc


def encode(document: dict, *, expected: dict) -> bytes:
    """Use the identical closed validation path for newly encoded evidence."""
    try:
        _validate(document, expected)
        raw = _dump(document)
        decode(raw, expected=expected)
        return raw
    except (ValueError, TypeError, UnicodeError, RecursionError, OverflowError) as exc:
        raise CodecError(str(exc)) from exc
