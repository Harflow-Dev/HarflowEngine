"""Closed settled collector absence codec; no runtime or release authority.

Captured collector transcripts are intentionally not admitted by this codec.
The producer consumes the actual original NoCreation verifier; decoded bytes
classify only that committed absence record, never an independent lane proof.
"""
from dataclasses import dataclass
import json
import re

from .held_writer_collector_no_creation import NoCreation, NoCreationReceipt
from .held_writer_held_trace_binding import HeldTraceBinding
from .policy import CustodyError

CAP = 16 * 1024 * 1024
_SCHEMA = 'd16-held-collector-evidence-v1'


def require(value, reason):
    if not value:
        raise CustodyError('committed_collector:' + reason)


@dataclass(frozen=True)
class Binding:
    packet: str
    lane_nonce: str
    attempt: str
    boot: str
    case_nonce: str


def _binding(binding):
    require(type(binding) is Binding, 'exact_binding')
    for name, size in (('packet', 64), ('lane_nonce', 32), ('attempt', 32),
                       ('case_nonce', 32)):
        value = getattr(binding, name)
        require(type(value) is str and re.fullmatch('[0-9a-f]{%d}' % size, value)
                is not None, 'binding_' + name)
    require(binding.case_nonce != binding.lane_nonce, 'distinct_case_lane_nonce')
    require(type(binding.boot) is str and re.fullmatch(
        '[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}', binding.boot) is not None,
        'binding_boot')
    return dict(packet=binding.packet, lane_nonce=binding.lane_nonce,
                attempt=binding.attempt, boot=binding.boot, case_nonce=binding.case_nonce)


def _receipt(receipt, binding):
    require(type(receipt) is NoCreationReceipt, 'exact_absence_receipt')
    require(type(receipt.collector_attempted) is bool
            and ((receipt.route == 'no_selection' and receipt.collector_attempted is False)
                 or (receipt.route == 'pre_acquisition' and receipt.collector_attempted is True)),
            'absence_route')
    require(receipt.attempt == binding.attempt and receipt.boot == binding.boot
            and receipt.nonce == binding.case_nonce, 'absence_binding')
    return dict(route=receipt.route, attempt=receipt.attempt, nonce=receipt.nonce,
                boot=receipt.boot, collector_attempted=receipt.collector_attempted)


def _encode(document):
    raw = json.dumps(document, sort_keys=True, separators=(',', ':'),
                     ensure_ascii=True, allow_nan=False).encode('ascii')
    require(0 < len(raw) <= CAP, 'file_cap')
    return raw


def _pairs(pairs):
    result = {}
    for name, value in pairs:
        require(name not in result, 'duplicate_key')
        result[name] = value
    return result


def produce_absent(no_creation, outcome, binding):
    """Consume the selected original verifier, never caller-made receipt data."""
    envelope = _binding(binding)
    require(type(no_creation) is NoCreation
            and type(no_creation.trace_binding) is HeldTraceBinding,
            'selected_original_noncreation')
    receipt = no_creation.produce(outcome)
    record = _receipt(receipt, binding)
    return _encode(dict(schema=_SCHEMA, variant='absent', disposition=81,
                        binding=envelope, receipt=record))


def decode_absent(raw, *, expected):
    """Check canonical exact bytes against independent attempt and case pins."""
    envelope = _binding(expected)
    require(type(raw) is bytes and 0 < len(raw) <= CAP, 'file_cap')
    try:
        document = json.loads(raw.decode('ascii'), object_pairs_hook=_pairs,
            parse_constant=lambda value: (_ for _ in ()).throw(
                CustodyError('committed_collector:json_constant')))
    except (UnicodeError, ValueError, TypeError, RecursionError) as exc:
        raise CustodyError('committed_collector:json_encoding') from exc
    require(type(document) is dict and set(document) ==
            {'schema', 'variant', 'disposition', 'binding', 'receipt'}, 'document_keys')
    require(document['schema'] == _SCHEMA and document['variant'] == 'absent'
            and type(document['disposition']) is int and document['disposition'] == 81,
            'absence_disposition')
    require(type(document['binding']) is dict and document['binding'] == envelope,
            'independent_binding')
    value = document['receipt']
    require(type(value) is dict and set(value) ==
            {'route', 'attempt', 'nonce', 'boot', 'collector_attempted'}, 'receipt_keys')
    require(all(type(value[name]) is str for name in ('route', 'attempt', 'nonce', 'boot')),
            'receipt_types')
    receipt = NoCreationReceipt(value['route'], value['attempt'], value['nonce'],
                                value['boot'], value['collector_attempted'])
    _receipt(receipt, expected)
    require(_encode(document) == raw, 'canonical_encoding')
    return receipt
