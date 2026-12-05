"""Canonical collector custody envelope from the actual retained producer.

Decoded evidence still requires the authenticated reopened ArtifactIO handoff,
independent original pins and later cross-role gates. This codec supplies no
launch selector, proof of artifact provenance, Result or lane release authority.
"""
from dataclasses import dataclass
import hashlib
import json

from .held_writer_committed_collector_capture import decode_structural
from .held_writer_committed_collector_replay import replay
from .held_writer_committed_collector_wire import (
    Witnesses, _keys, _witnesses, _canonical, _pairs,
)
from .policy import CustodyError

CAP = 16 * 1024 * 1024


def require(value, reason):
    if not value:
        raise CustodyError('collector_witness:' + reason)


@dataclass(frozen=True)
class Decoded:
    structural: object
    witnesses: Witnesses
    custody: object
    sha256: str


def decode(raw, *, structural_pins, replay_pins):
    """Restore exact witness types and execute the shared retained-byte replay."""
    require(type(raw) is bytes and 0 < len(raw) <= CAP, 'file_cap')
    try:
        document = json.loads(raw.decode('ascii'), object_pairs_hook=_pairs,
            parse_constant=lambda x: (_ for _ in ()).throw(CustodyError('collector_witness:constant')))
    except (ValueError, TypeError, UnicodeError, RecursionError) as exc:
        raise CustodyError('collector_witness:encoding') from exc
    _keys(document, 'schema variant structural witnesses')
    require(document['schema'] == 'd16-held-collector-evidence-v1'
            and document['variant'] == 'captured-custody' and _canonical(document) == raw,
            'canonical_schema')
    structural = decode_structural(_canonical(document['structural']), pins=structural_pins)
    witnesses = _witnesses(document['witnesses'], False)
    require(_witnesses(witnesses, True) == document['witnesses'], 'witness_roundtrip')
    custody = replay(structural, structural_pins=structural_pins,
                     pins=replay_pins, witnesses=witnesses)
    return Decoded(structural, witnesses, custody, hashlib.sha256(raw).hexdigest())
