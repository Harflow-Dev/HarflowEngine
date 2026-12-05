"""Cross-artifact agreement check for one settled healthy run.

Pure and wrapper-side: decodes the reopened trace and sampler artifacts with
caller-supplied independent pins and refuses any disagreement between them.
"""
from dataclasses import dataclass

from . import held_writer_committed_sampler_artifact as sampler_artifact
from . import held_writer_committed_trace_observation as trace_observation
from .held_writer_committed_collector import Binding
from .held_writer_committed_transaction import verify_authenticated_handoff
from .held_writer_lane import OriginalWait, ProcessIdentity
from .held_writer_lane_proof import CollectorChainIdentity
from .policy import CustodyError

_ROLES = ('collector_evidence', 'sampler_evidence')
_SETTLED_HEALTHY = 80


def require(value, reason):
    if not value:
        raise CustodyError('settled_agreement:' + reason)


@dataclass(frozen=True)
class AgreementPins:
    """Independent decode pins; never derived from the lane proof."""
    trace_structural: object
    trace_replay: object
    sampler: object
    sampler_checkpoint: dict


@dataclass(frozen=True)
class SettledAgreement:
    trace: object
    sampler: object
    trace_sha256: str
    sampler_sha256: str
    collector_chain: CollectorChainIdentity
    collector_wait: OriginalWait


def _select(receipts, role):
    """Select the independently reopened receipt for a fixed role."""
    matches = [r for r in receipts if r.role == role]
    require(len(matches) == 1, 'role_' + role)
    return matches[0].raw


def _check_samples(trace, sampler):
    captures = sampler.checkpoints
    require(len(captures) == 2 and trace.sample_sha256 == tuple(c.sha256 for c in captures),
            'sample_digests')
    require(captures[1].capture['end_ns'] < trace.close_started_ns, 'post_before_close')


def _check_pins(context, pins):
    sampler = dict(pins.sampler.supervisor)
    identity = pins.trace_replay.supervisor.identity
    # Pin-consistency checks: each decoder already binds its artifact to its own pin.
    require((identity.pid, identity.start_seconds, identity.start_microseconds,
             identity.boot_uuid) == (sampler['pid'], sampler['start_seconds'],
             sampler['start_microseconds'], sampler['boot'])
            and identity.boot_uuid == pins.sampler.boot == context.boot,
            'supervisor_identity')
    require(pins.trace_replay.ready_ns == pins.sampler.start_ns, 'ready_pin')


def _check_collector(trace, binding, pins):
    require(pins.trace_structural.binding == binding, 'collector_binding')
    require(pins.trace_structural.writer_pid ==
            pins.sampler_checkpoint['roles']['writer']['pid'], 'collector_writer')
    result = trace.collector.result
    require(all(getattr(result, name) is True for name in
                ('attempted', 'creation_attempted', 'acquired', 'bound',
                 'raw_valid', 'metadata_valid', 'custody_settled'))
            and result.ready_adverse is False, 'collector_result')
    require(trace.collector.witnesses.final.capture_failed is False,
            'collector_capture_failed')


def _collector_original(trace, observation, pins):
    supervisor = pins.trace_replay.supervisor.identity
    expected = ProcessIdentity(supervisor.pid, 503,
        f'{supervisor.start_seconds}.{supervisor.start_microseconds:06d}',
        supervisor.boot_uuid)
    require(observation.child_wait.identity == expected, 'collector_supervisor_identity')
    custody = trace.collector.custody
    root = dict(custody.chain[0])
    require(root['pid'] == custody.original_pid
            and root['ppid'] == observation.child_wait.identity.pid
            and root['uid'] == 0 and root['boot'] == expected.boot
            and root['path'] == '/usr/bin/sudo', 'collector_root_identity')
    seconds, microseconds = root['birth']
    birth = f'{seconds}.{microseconds:06d}'
    chain = CollectorChainIdentity(root['pid'], root['ppid'], root['uid'],
                                   root['boot'], birth, root['path'])
    wait = OriginalWait(ProcessIdentity(root['pid'], root['uid'], birth, root['boot']),
                        custody.raw_status)
    return chain, wait


def verify_handoff(io, context, receipts, linked, observation, *, pins):
    verify_authenticated_handoff(io, context, receipts, linked, observation)
    require(type(pins) is AgreementPins, 'independent_pins')
    raw_trace = _select(receipts, 'collector_evidence')
    raw_sampler = _select(receipts, 'sampler_evidence')
    trace = trace_observation.decode(raw_trace, structural_pins=pins.trace_structural,
                                     replay_pins=pins.trace_replay)
    binding = Binding(context.packet, context.lane_nonce, context.attempt, context.boot,
                      context.case_nonce)
    sampler = sampler_artifact.decode(raw_sampler, binding=binding, pins=pins.sampler,
        checkpoint_pins=pins.sampler_checkpoint, settled_status=_SETTLED_HEALTHY)
    _check_samples(trace, sampler)
    # Pin checks run after both decodes: a refusal shows both artifacts decoded under their pins.
    _check_pins(context, pins)
    _check_collector(trace, binding, pins)
    chain, wait = _collector_original(trace, observation, pins)
    return SettledAgreement(trace, sampler, trace.sha256, sampler.sha256, chain, wait)
