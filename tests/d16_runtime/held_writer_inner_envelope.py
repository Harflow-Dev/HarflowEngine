"""Pure original-inner data codec; decoded values confer no authority."""
import hashlib
import json
import re

from .held_writer_lane import BoundLock, FileIdentity, LaneBinding
from .held_writer_owner_handoff import (
    AuthResult, Classification, Context, Envelope, InnerSpec, OwnedStatus,
)
from .held_writer_owner_session import (
    InnerInput, KernelIdentity, OwnerSample, Terminal, lane_process_identity,
)


class Refusal(ValueError):
    pass


_SCHEMA = 'd16-held-inner-envelope-v1'
_KEYS = {'schema', 'packet_sha256', 'lane_nonce', 'pre_acquisition_sha256',
         'registered_boot', 'label', 'lock_mode', 'holder_mode', 'terminal',
         'outer', 'lane'}


def _require(value, reason):
    if not value:
        raise Refusal(reason)


def _integer(value, low, high):
    _require(type(value) is int and low <= value <= high, 'integer_range')
    return value


def _text(value, pattern):
    _require(type(value) is str and re.fullmatch(pattern, value) is not None,
             'text_shape')
    return value


def _boot(value):
    return _text(value, r'[\x21\x23-\x5b\x5d-\x7e]{1,128}')


def _object(value, keys):
    _require(type(value) is dict and set(value) == set(keys), 'object_fields')
    return value


def _pairs(pairs):
    result = {}
    for key, value in pairs:
        _require(key not in result, 'duplicate_field')
        result[key] = value
    return result


def _canonical(value):
    return json.dumps(value, sort_keys=True, separators=(',', ':'),
                      ensure_ascii=True, allow_nan=False).encode('ascii')


def _file(value):
    _object(value, ('device', 'inode'))
    return FileIdentity(_integer(value['device'], 0, 2**64 - 1),
                        _integer(value['inode'], 1, 2**64 - 1))


def _decode(value, packet, nonce, predecessor, boot, label):
    _object(value, _KEYS)
    _require(value['schema'] == _SCHEMA, 'schema')
    for key, expected, pattern in (
            ('packet_sha256', packet, r'[0-9a-f]{64}'),
            ('lane_nonce', nonce, r'[0-9a-f]{32}'),
            ('pre_acquisition_sha256', predecessor, r'[0-9a-f]{64}'),
            ('label', label, r'[A-Za-z0-9_.-]{1,80}')):
        _text(expected, pattern)
        _text(value[key], pattern)
        _require(value[key] == expected, 'independent_binding')
    _boot(boot)
    _require(_boot(value['registered_boot']) == boot, 'registered_boot')
    outer = _object(value['outer'], ('pid', 'parent', 'uid', 'start_seconds',
                                    'start_microseconds', 'boot'))
    _require(_boot(outer['boot']) == boot, 'outer_boot')
    identity = KernelIdentity(
        _integer(outer['pid'], 1, 2**31 - 1),
        _integer(outer['parent'], 1, 2**31 - 1),
        _integer(outer['uid'], 503, 503),
        _integer(outer['start_seconds'], 0, 2**63 - 1),
        _integer(outer['start_microseconds'], 0, 999999), boot)
    terminal = _object(value['terminal'], ('device', 'group', 'session'))
    tty = Terminal(_integer(terminal['device'], 1, 2**64 - 1),
                   _integer(terminal['group'], 1, 2**31 - 1),
                   _integer(terminal['session'], 1, 2**31 - 1))
    lane = _object(value['lane'], ('lock', 'holder', 'holder_bytes_hex'))
    holder = bytes.fromhex(_text(lane['holder_bytes_hex'], r'(?:[0-9a-f]{2}){1,128}'))
    binding = LaneBinding(packet, nonce, lane_process_identity(identity),
                          _file(lane['lock']), _file(lane['holder']), holder)
    return InnerInput(OwnerSample(tty, identity), boot, binding, label,
                      _integer(value['lock_mode'], 0o755, 0o755),
                      _integer(value['holder_mode'], 0o644, 0o644), packet, nonce)


def decode_inner(raw, *, context, expected_packet_sha256, expected_lane_nonce,
                 expected_pre_acquisition_sha256, expected_boot, expected_label):
    """Bind canonical bytes to independently supplied receiving packet fields."""
    _require(type(context) is Context, 'local_context')
    _require(type(raw) is bytes and 0 < len(raw) <= 4096, 'envelope_size')
    try:
        value = json.loads(raw.decode('ascii'), object_pairs_hook=_pairs)
        _require(_canonical(value) == raw, 'noncanonical_encoding')
        expected = _decode(value, expected_packet_sha256, expected_lane_nonce,
                           expected_pre_acquisition_sha256, expected_boot,
                           expected_label)
    except (UnicodeError, ValueError, TypeError, RecursionError) as error:
        if isinstance(error, Refusal):
            raise
        raise Refusal('invalid_encoding') from error
    return Envelope(context, raw), expected


def _record(outer, lane, boot, label, predecessor):
    _require(type(outer) is OwnerSample and type(outer.identity) is KernelIdentity
             and type(outer.terminal) is Terminal, 'typed_outer')
    _require(type(lane) is LaneBinding and type(lane.lock) is FileIdentity
             and type(lane.holder) is FileIdentity
             and type(lane.holder_bytes) is bytes, 'typed_lane')
    identity, terminal = outer.identity, outer.terminal
    return dict(schema=_SCHEMA, packet_sha256=lane.packet, lane_nonce=lane.nonce,
                pre_acquisition_sha256=predecessor, registered_boot=boot,
                label=label, lock_mode=0o755, holder_mode=0o644,
                terminal=dict(device=terminal.fd0_device, group=terminal.group,
                              session=terminal.session),
                outer=dict(pid=identity.pid, parent=identity.parent, uid=identity.uid,
                           start_seconds=identity.start_seconds,
                           start_microseconds=identity.start_microseconds,
                           boot=identity.boot),
                lane=dict(lock=dict(device=lane.lock.device, inode=lane.lock.inode),
                          holder=dict(device=lane.holder.device, inode=lane.holder.inode),
                          holder_bytes_hex=lane.holder_bytes.hex()))


def encode_inner(spec, bound_lock, *, outer, registered_boot, label,
                 expected_packet_sha256, expected_lane_nonce, context):
    """Preserve the original stage-one spec and encode only closed stage-two data."""
    _require(type(context) is Context and type(spec) is InnerSpec
             and spec.context is context and type(spec.envelope) is Envelope
             and spec.envelope.context is context, 'original_context')
    auth = spec.authentication
    _require(type(auth) is AuthResult and auth.context is context
             and auth.classification is Classification.ACCEPTED
             and type(auth.status) is OwnedStatus
             and auth.status.context is context
             and auth.status.original is not None and auth.status.receipt is not None
             and type(auth.status.raw_status) is int
             and auth.status.raw_status == 0, 'original_authentication_status')
    raw = spec.envelope.binding
    _require(type(raw) is bytes and 0 < len(raw) <= 65536, 'stage_one_bytes')
    _require(type(bound_lock) is BoundLock, 'bound_lock')
    predecessor = hashlib.sha256(raw).hexdigest()
    record = _record(outer, bound_lock.binding, registered_boot, label, predecessor)
    expected = _decode(record, expected_packet_sha256, expected_lane_nonce,
                       predecessor, registered_boot, label)
    wrapper = bound_lock.binding.wrapper
    _require(type(wrapper) is type(expected.lane.wrapper)
             and type(wrapper.pid) is int and type(wrapper.uid) is int
             and type(wrapper.start) is str and type(wrapper.boot) is str
             and wrapper == expected.lane.wrapper, 'original_wrapper')
    encoded = _canonical(record)
    _require(len(encoded) <= 4096, 'envelope_size')
    return encoded
