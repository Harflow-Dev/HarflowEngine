"""Export only original, already-settled host sampler evidence without effects."""
from .held_writer_host_connect import HostConnect, Sampling
from .held_writer_sampler import Sampler
from .held_writer_sampler_system import SamplerSystem
from .held_writer_fresh_admission import FreshAdmission
from .held_writer_supervisor import Supervisor, Outcome
from .held_writer_checkpoint import Projection, observe
from .held_writer_interruption import Interruption
from .held_writer_owned_metadata_identity import OwnedMetadataIdentityTransport
from .held_writer_committed_collector_producer import _source as _original_source
from .held_writer_committed_sampler_registry import _pins, require
from . import held_writer_committed_sample_capture as checkpoint
from .held_writer_committed_sampler_artifact import encode_document, decode
from .pid_trace_kernel import argv as kernel_argv
from .policy import CustodyError


def _method(value, receiver, function):
    return (getattr(value, '__self__', None) is receiver
            and getattr(value, '__func__', None) is function)


def _roster(source):
    require(type(source.acquisitions) is list and len(source.acquisitions) <= 256,
            'actual_acquisition_roster')
    result = []
    for entry in source.acquisitions:
        require(type(entry) is dict and entry.get('raw') is not None, 'actual_acquisition')
        pid = SamplerSystem._raw_pid(entry)
        require(type(pid) is int, 'actual_original_pid')
        result.append(pid)
    require(len(result) == len(set(result)), 'actual_unique_originals')
    return tuple(result)


def _ordinary_source(host, parent, roles, pins, checkpoint_pins):
    sampling = host.sampling
    require(host.sampling_attempted is True and type(sampling) is Sampling
            and host.factory_returns.get('sampler') is sampling
            and type(sampling.sampler) is Sampler
            and type(sampling.registry) is SamplerSystem, 'original_sampling_factory')
    sampler, ordinary = sampling.sampler, sampling.registry
    require(_method(sampler.role_probe, ordinary, SamplerSystem.role_probe)
            and _method(sampler.metadata, ordinary, SamplerSystem.metadata)
            and ordinary.actual_originals is True
            and ordinary.now_ns is sampler.now_ns is host.now_ns
            and sampler.ready_ns == pins.start_ns
            and sampler.pinned == ordinary.pinned == checkpoint_pins
            and ordinary.boot == pins.boot and ordinary.kernel == tuple(kernel_argv(pins.kernel_reader))
            and ordinary.lsof == pins.lsof_argv
            and tuple(ordinary.pinned['roles']) == tuple(name for name, _ in pins.roles)
            and ordinary.allowed_pids == {1, *(row['pid'] for row in roles.values())}
            and type(ordinary._io) is OwnedMetadataIdentityTransport
            and ordinary._io._identity_parent == parent['pid']
            and ordinary._io._identity_boot == pins.boot
            and ordinary.interruption is None and ordinary.blocked is False,
            'original_ordinary_binding')
    ordinary_roles = ['metadata_'+str(i+1) for i in range(len(ordinary.acquisitions))]
    _original_source(ordinary._io, ordinary_roles)
    raw_originals = [entry['raw'] for entry in ordinary.acquisitions]
    require(all(ordinary._io.retained_originals[name] is raw
                for name, raw in zip(ordinary_roles, raw_originals)), 'ordinary_acquisition_originals')
    retained = host.retained_scopes['sampler']
    require(type(retained) is list and len(retained) == len(raw_originals)
            and all(a is b for a, b in zip(retained, raw_originals)), 'full_factory_retention')
    return ordinary


def _fresh_source(host, parent, ordinary, pins, checkpoint_pins):
    provider = host.admission.registry
    require(host.require_raw_fresh_admission is True and host._raw_fresh_admission_mode is True
            and type(provider) is FreshAdmission and host._fresh_provider is provider
            and _method(host.admission.probe, provider, FreshAdmission.probe)
            and provider._host_binding == (host.guard, host.keeper_now_ns, parent['pid'], pins.boot)
            and provider.guard is host.guard and provider.now_ns is host.keeper_now_ns
            and provider.registry is provider._io is provider.transport
            and provider.registry is not ordinary._io
            and provider.pinned == checkpoint_pins and provider.supervisor == parent
            and provider.boot == pins.boot and provider.lsof is None
            and provider.kernel == tuple(kernel_argv(pins.kernel_reader))
            and provider.interruption is None and provider.blocked is False
            and type(provider.registry) is OwnedMetadataIdentityTransport
            and provider.actual_originals is True,
            'original_fresh_binding')
    # Pure configuration comparison; never invokes a clock or child operation.
    provider._subject_scope()
    require(provider._options['pinned'] == checkpoint_pins
            and provider._options['now_ns'] is host.keeper_now_ns
            and provider.registry.config == provider._catalog
            and provider.registry._identity_parent == parent['pid']
            and provider.registry._identity_boot == pins.boot
            and provider.registry._identity_uid == 503
            and provider.registry._prereap_kind == 'bsdinfo-prereap'
            and provider.registry._census_binding is provider.registry._census_query
            and all(getattr(provider.registry, key) is value
                    for key, value in provider._callbacks.items()), 'fresh_configuration')
    fresh_roles = ['metadata_'+str(i+1) for i in range(len(provider.acquisitions))]
    _original_source(provider.registry, fresh_roles)
    fresh_originals = [entry['raw'] for entry in provider.acquisitions]
    require(all(provider.registry.retained_originals[name] is raw
                for name, raw in zip(fresh_roles, fresh_originals)), 'fresh_acquisition_originals')
    require(host._ready_metadata_ports is None or 'fresh' in host.retained_scopes,
            'selected_fresh_factory_retention')
    if 'fresh' in host.retained_scopes:
        retained_fresh = host.retained_scopes['fresh']
        require(type(retained_fresh) is list and len(retained_fresh) == len(fresh_originals)
                and all(a is b for a, b in zip(retained_fresh, fresh_originals)),
                'full_fresh_factory_retention')
    require(type(host.fresh_attempted) is bool and type(provider.used) is bool,
            'fresh_attempt_types')
    if not host.fresh_attempted:
        provider.binding_check(host.guard, host.keeper_now_ns, parent['pid'], pins.boot)
    else:
        require(provider.used is True, 'fresh_partial_attempt')
    return provider


def _sample_bytes(host, checkpoint_pins):
    samples = []
    require(type(host.samples) is list and len(host.samples) <= 2, 'actual_sample_roster')
    for result in host.samples:
        require(type(result) is tuple and len(result) == 3
                and type(result[0]) is Projection and type(result[1]) is dict
                and type(result[2]) is dict
                and observe(checkpoint_pins, result[1]) == result[0], 'actual_sample_return')
        samples.append(checkpoint.encode(result[1], pinned=checkpoint_pins).decode('ascii'))
    return samples


def produce(host, supervisor, outcome, *, binding, pins, checkpoint_pins):
    """No clock, wait or settlement callbacks: the exact returned outcome proves settlement."""
    try:
        parent, roles = _pins(pins)
        require(type(host) is HostConnect and type(supervisor) is Supervisor
                and type(outcome) is Outcome and supervisor._returned_outcome is outcome
                and outcome.kind in ('confirmed', 'adverse_settled')
                and _method(supervisor.p.sampler_settled, host, HostConnect.sampler_settled)
                and supervisor.p.now_ns is host.now_ns
                and supervisor.original is host.original is outcome.original
                and supervisor.keeper is host.keeper is outcome.keeper
                and outcome.evidence_deadline_ns == supervisor.deadline == pins.deadline_ns
                and supervisor.boot == host.boot == binding.boot == pins.boot
                and supervisor.nonce == host.nonce == binding.case_nonce,
                'exact_settled_host_supervisor')
        require(type(host.guard) is Interruption and host.guard.original is None
                and host.ready_bytes is not None and host.final_decoded is not None
                and host.final_snapshot is not None
                and host.keeper.snapshot.ready_ns == pins.start_ns
                and host.supervisor_identity == parent,
                'original_guard_ready_window')
        ordinary = _ordinary_source(host, parent, roles, pins, checkpoint_pins)
        provider = _fresh_source(host, parent, ordinary, pins, checkpoint_pins)
        samples = _sample_bytes(host, checkpoint_pins)
        ordinary_section = dict(evidence=ordinary.evidence(), transcript=ordinary.retained_transcript(),
            source=dict(factory_attempted=True, factory_returned=True, registry_bound=True,
                        retained_originals=_roster(ordinary)))
        fresh_section = dict(evidence=provider.evidence(),
            raw_streams={k: bytes(v) for k, v in provider.registry.raw.items()},
            inputs=dict(provider.inputs), source=dict(gate_attempted=host.fresh_attempted,
                provider_used=provider.used, registry_bound=True, retained_originals=_roster(provider)))
        status = 80 if outcome.kind == 'confirmed' else 81
        raw = encode_document(binding=binding, disposition=status, ordinary=ordinary_section,
                              fresh=fresh_section, checkpoints=samples)
        decode(raw, binding=binding, pins=pins, checkpoint_pins=checkpoint_pins, settled_status=status)
        require(host.guard.original is None and supervisor._returned_outcome is outcome,
                'post_export_original_guard')
        return raw
    except (TypeError, ValueError, KeyError, AttributeError, RecursionError) as exc:
        raise CustodyError('committed_sampler:producer_shape') from exc
