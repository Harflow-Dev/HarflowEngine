"""Canonical collector custody envelope from the actual retained producer.

Decoded evidence still requires the authenticated reopened ArtifactIO handoff,
independent original pins and later cross-role gates. This codec supplies no
launch selector, proof of artifact provenance or lane release authority.
"""
from dataclasses import dataclass
import hashlib
import json

from .held_writer_committed_collector_capture import decode_structural
from .held_writer_committed_collector_replay import replay
from .held_writer_collector_turn import Result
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
    result: Result


def _result(document, structural, witnesses, digest):
    """Reconstruct predicates only from the successfully checked captured route."""
    captured = document['structural']
    record = captured['root']['registry']
    final = witnesses.final
    start, ready = captured['start_ns'], captured['ready_ns']
    evidence_end = ready + 60_000_000_000
    timely = (ready <= start <= captured['start_post_ns'] < ready + 30_000_000_000
              and start <= record['wait_ns'] < evidence_end
              and set(record['eof_ns']) == set(record['eof'])
              and all(start <= value < evidence_end for value in record['eof_ns'].values()))
    raw_valid = bool(final.clock_error is None and timely and record['wait'] == 0
                     and all(record['eof'].values()) and not final.trace_loss
                     and not final.trace_journal_failed and not structural.stderr)
    metadata_valid = bool(final.clock_error is None and final.metadata_valid
                          and not final.metadata_loss and not final.metadata_journal_failed)
    # This bounded summary identifies replay-derived evidence rather than
    # presenting itself as the unavailable live Collector.result snapshot.
    evidence = dict(provenance='canonical-captured-custody-exact-replay',
        witness_sha256=digest, original_pid=structural.original_pid,
        ready_ns=ready, start_ns=start, start_post_ns=captured['start_post_ns'],
        wait_ns=record['wait_ns'], eof_ns=record['eof_ns'], wait=record['wait'],
        diagnostics=final.diagnostics, trace_loss=final.trace_loss,
        metadata_loss=final.metadata_loss, clock_error=final.clock_error,
        capture_failed=final.capture_failed)
    return Result(True, True, True, True, raw_valid, metadata_valid, True,
                  bool(final.diagnostics) or not raw_valid,
                  json.dumps(evidence, sort_keys=True, separators=(',', ':')))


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
    digest = hashlib.sha256(raw).hexdigest()
    result = _result(document, structural, witnesses, digest)
    return Decoded(structural, witnesses, custody, digest, result)
