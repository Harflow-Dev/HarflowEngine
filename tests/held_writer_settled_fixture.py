"""Shared builders for the settled healthy integration test.

One simulated run on one boot and one supervisor identity feeds both
committed producers. HeldTraceBinding.pair() is real, so the pair completion
is genuine. Seeded, not driven:
- the binding's bookend ClockPoints and its attempt flags;
- the Sampler, built with object.__new__ and given the system's ports;
- host.ready_bytes, host.final_decoded and host.original;
- the keeper snapshot, a SimpleNamespace;
- Supervisor._returned_outcome (Supervisor.run is not driven).
"""
import json
from copy import deepcopy
from dataclasses import replace
from types import SimpleNamespace

import test_d16_held_writer_actual_originals_sampler as actual_tests
import test_d16_held_writer_committed_collector_capture as capture_tests
import test_d16_held_writer_committed_collector_replay as replay_tests
import test_d16_held_writer_committed_sample_capture as sample_tests
import test_d16_held_writer_committed_sampler as sampler_tests
import test_d16_held_writer_committed_sampler_artifact as artifact_tests
import test_d16_held_writer_fresh_admission as fresh_tests
import test_d16_held_writer_host_connect as host_tests
import test_d16_held_writer_sampler_system as system_tests
from test_d16_held_writer_committed_artifacts import fixture as artifact_fixture
from test_d16_held_writer_committed_lane_bridge import ATTEMPT
from test_d16_held_writer_lane_proof import BOOT, CASE_NONCE
from test_d16_held_writer_trace_row import TRACE_SHA

from d16_runtime import held_writer_committed_sampler_artifact as sampler_artifact
from d16_runtime import held_writer_committed_trace_observation as trace_observation
from d16_runtime.held_writer_committed_collector_producer import produce_witness
from d16_runtime.held_writer_committed_sampler_producer import produce as produce_sampler
from d16_runtime.held_writer_committed_sampler_registry import Pins
from d16_runtime.held_writer_committed_trace_producer import produce as produce_trace
from d16_runtime.held_writer_checkpoint import Projection
from d16_runtime.held_writer_held_trace_binding import HeldTraceBinding
from d16_runtime.held_writer_host_connect import Admission, Sampling
from d16_runtime.held_writer_owned_metadata_identity import (
    CensusObservation, MetadataKernelObservation,
)
from d16_runtime.held_writer_sampler import Sampler
from d16_runtime.held_writer_settled_agreement import AgreementPins
from d16_runtime.held_writer_supervisor import Outcome, Supervisor
from d16_runtime.held_writer_trace_row import ClockPoint

READY_NS = 10_000_000_000
# Offsets from READY_NS. The pre checkpoint ends near +1.4 microseconds.
COLLECTOR_BASE_NS = 2_000        # collector clock base, after the pre checkpoint
TRACE_SPAN_NS = 50_000_000       # collector start to both EOFs
POST_START_NS = 60_000_000       # post checkpoint, after the EOFs
CLOSE_START_NS = 100_000_000     # keeper close, after the post checkpoint
CLOSE_END_NS = 101_000_000
ROW_US = 10_020_000              # fs_usage row clock, inside start..EOF
SUPERVISOR_START = (2000, 1)


def sampler_binding():
    """Sampler decode binding matching the bridge's committed context."""
    base = artifact_fixture()[1]
    return sampler_artifact.Binding(base.packet_sha256, base.lane_nonce, ATTEMPT,
                                    BOOT, CASE_NONCE)


def _ordinary(fixture, system):
    for index in range(2):
        if index:
            fixture.clock.value = READY_NS + POST_START_NS
        for name, role in fixture.pinned['roles'].items():
            system.role_probe(name, role['pid'], fixture.deadline)
        system.metadata(system.lsof, fixture.deadline)
        for name, role in fixture.pinned['roles'].items():
            system.role_probe(name, role['pid'], fixture.deadline)
    return dict(evidence=system.evidence(), transcript=system.retained_transcript(),
        source=dict(factory_attempted=True, factory_returned=True, registry_bound=True,
            retained_originals=tuple(r.pid for r in system._io.retained_originals.values())))


def _sampler_inputs(supervisor_start, checkpoint):
    art = artifact_tests.CommittedSamplerArtifactTests()
    fixture, system, base = sampler_tests.CommittedSamplerTests().make_system()
    cpins, capture = deepcopy(checkpoint) if checkpoint else art._checkpoint_fixture(fixture)
    art._bind_sample_filesystem(fixture, system, cpins, capture)
    fixture.clock.value = READY_NS + 1000
    fixture.deadline = fixture.clock.value + 1_000_000_000
    supervisor = dict(base.supervisor)
    supervisor.update(start_seconds=supervisor_start[0], start_microseconds=supervisor_start[1])
    pins = Pins(base.kernel_reader, tuple(supervisor.items()),
        tuple((n, tuple(r.items())) for n, r in cpins['roles'].items()),
        base.boot, READY_NS, fixture.deadline, system.lsof)
    ordinary = _ordinary(fixture, system)
    captures = art._wire_captures(ordinary, pins, cpins, capture)
    return SimpleNamespace(art=art, system=system, cpins=cpins, capture=capture,
        pins=pins, supervisor=supervisor, captures=captures)


def _fresh_host(s):
    """Host with a used fresh provider, built on real fake ports."""
    ffix, fsys = actual_tests.ActualOriginalSamplerTests().make_system()
    s.art._bind_sample_filesystem(ffix, fsys, s.cpins, s.capture)
    ffix.clock.value = READY_NS + 5_000_000
    ffix.deadline = ffix.clock.value + 500_000_000
    popen, kernel, ps = ffix.popen, ffix.kernel_bytes, ffix.ps_bytes
    def spawn(argv, **kwargs):
        child = popen(argv, **kwargs)
        child.args = tuple(argv)
        return s.art._offset_child(child, 1000)
    ffix.popen = spawn
    sup, boot = s.supervisor, s.pins.boot
    def kernel_bytes(pid):
        if pid != sup['pid']:
            return kernel(pid)
        row = dict(pid=pid, parent=1, uid=503, status=2, start_seconds=sup['start_seconds'],
            start_microseconds=sup['start_microseconds'], boot=boot)
        return b'D16-KERNEL ' + json.dumps(row, separators=(',', ':')).encode() + b'\n'
    ffix.kernel_bytes = kernel_bytes
    ffix.ps_bytes = lambda: ps() + f"{sup['pid']} 1 503 {sup['executable']}\n".encode()
    meta = lambda c: MetadataKernelObservation(c.pid, sup['pid'], 503, boot, 2000 + c.pid, 1,
                                               'bsdinfo-prereap', 5)
    census = lambda c: CensusObservation(c.pid, sup['pid'], 503, 0, boot, 2000 + c.pid, 1, 'live', 2)
    provider = fresh_tests.FreshAdmission(pinned=s.cpins, supervisor=sup, boot=boot,
        kernel_reader=s.pins.kernel_reader, popen=ffix.popen, original_type=system_tests.FakeChild,
        waitpid=ffix.waitpid, selector_factory=lambda: system_tests.FakeSelector(ffix),
        reader=ffix.read, set_blocking=lambda *a: None, writer=ffix.write, pause=lambda _: None,
        now_ns=ffix.clock, recorder=ffix.record, env={'PATH': '/usr/bin'},
        metadata_query=meta, census_query=census, retain=[].append)
    host = host_tests.HostConnectTests().make_host(base=s.cpins['base'], boot=boot,
        nonce=CASE_NONCE, supervisor_identity=sup, now_ns=ffix.clock,
        admission=Admission(provider, provider.probe), require_raw_fresh_admission=True)
    provider.probe(s.cpins, sup, ffix.deadline)
    host.fresh_attempted = True
    host.retained_scopes['fresh'] = [e['raw'] for e in provider.acquisitions]
    return host


def _seed_sampling(host, s):
    sampler = object.__new__(Sampler)
    sampler.now_ns, sampler.ready_ns = host.now_ns, s.pins.start_ns
    sampler.role_probe, sampler.metadata = s.system.role_probe, s.system.metadata
    sampler.pinned = s.cpins
    s.system.now_ns = host.now_ns
    host.sampling, host.sampling_attempted = Sampling(sampler, s.system), True
    host.factory_returns['sampler'] = host.sampling
    host.retained_scopes['sampler'] = [e['raw'] for e in s.system.acquisitions]
    host.ready_bytes, host.final_decoded = b'ready-frame', object()
    codec = sample_tests.codec
    decoded = [codec.decode(text.encode('ascii'), pinned=s.cpins) for text in s.captures]
    host.samples = [(d.projection, d.capture, {}) for d in decoded]
    host.original, host.keeper = object(), SimpleNamespace(snapshot=None)


def _trace_stdout(host, writer_pid):
    descriptor = host.samples[0][1]['stdout_descriptor']
    path = host.sampling.sampler.pinned['state_root'] + '/store.identity'
    return (f"00:00:10.{ROW_US % 1_000_000:06d} open F={descriptor['fd'] + 1} {path} "
            f"0.000001 harflow-ctl.{writer_pid}\n").encode('ascii')


def _collector(host, s):
    writer = s.cpins['roles']['writer']['pid']
    collector_fixture = capture_tests.CollectorFixture(boot=BOOT,
        supervisor=s.supervisor['pid'], writer=writer, clock_base=READY_NS + COLLECTOR_BASE_NS,
        trace_stdout=_trace_stdout(host, writer))
    collector_fixture.pins = replace(collector_fixture.pins, binding=sampler_binding())
    return replay_tests.CommittedCollectorReplayTests().settled_fixture(
        fixture=collector_fixture, trace_span_ns=TRACE_SPAN_NS,
        supervisor_birth=(s.supervisor['start_seconds'], s.supervisor['start_microseconds']))


def _bookends(collector, eof):
    start, end = collector.start_ns // 1000 - 1, eof // 1000 + 1
    return (ClockPoint(start - 1, start, start, '1970-01-01', 0),
            ClockPoint(end, end, end + 1, '1970-01-01', 0))


def _pair(host, collector, close_start, close_end):
    """Seed bookends and attempt flags; run the real pair."""
    binding = HeldTraceBinding(wall_reader=lambda: (1_797_000_000_000_000, 0),
                               tracer_sha256=TRACE_SHA)
    binding.bind(host)
    binding.collector = host.collector = collector
    record = collector.trace.registry['trace']['eof_ns']
    eof = max(record['stdout'], record['stderr'])
    binding.before, binding.after = _bookends(collector, eof)
    binding.fresh_accepted = binding.start_attempted = binding.finish_attempted = True
    host.keeper.snapshot = host.final_snapshot = SimpleNamespace(done=True, wait_status=0,
        stdout_eof=True, stderr_eof=True, faults=(), pending=(), stderr=b'',
        close_reason='requested', close_error=None, close_error_ns=None,
        ready_ns=collector.ready_ns, ready_received_ns=collector.ready_ns + 1,
        close_started_ns=close_start, close_completed_ns=close_end,
        final_received_ns=collector.ready_ns + 71_000_000_000)
    pre, post = host.samples[0][0], host.samples[1][0]
    assert isinstance(pre, Projection)
    binding.pair(collector.ready_ns, collector.start_ns, eof, close_start, close_end, pre, post)
    return binding


def build_run(*, supervisor_start=SUPERVISOR_START, like=None):
    """Build both producers' artifacts from one simulated healthy run.

    `like` reuses another run's checkpoint fixture (its scratch state root is
    random per build) so captures, and their digests, are identical.
    """
    s = _sampler_inputs(supervisor_start, like and like.checkpoint)
    host = _fresh_host(s)
    _seed_sampling(host, s)
    structural, _raw, _transcript, replay_pins, _w, _root, _leaf, collector = _collector(host, s)
    close_start, close_end = READY_NS + CLOSE_START_NS, READY_NS + CLOSE_END_NS
    binding = _pair(host, collector, close_start, close_end)
    supervisor = Supervisor(binding.ports(), spec_path=host.base,
        expected_parent=host.supervisor_identity, expected_boot=host.boot,
        expected_groups={'gid': 503, 'egid': 503, 'supplementary': ()}, nonce=host.nonce)
    supervisor.original, supervisor.keeper = host.original, host.keeper
    supervisor.deadline = s.pins.deadline_ns
    outcome = Outcome('confirmed', (), host.original, (), host.keeper, False, s.pins.deadline_ns)
    supervisor._returned_outcome = outcome
    raw_sampler = produce_sampler(host, supervisor, outcome, binding=sampler_binding(),
                                  pins=s.pins, checkpoint_pins=s.cpins)
    raw_trace = produce_trace(binding, supervisor, outcome, structural_pins=structural,
                              replay_pins=replay_pins)
    witness = produce_witness(collector, structural_pins=structural, replay_pins=replay_pins)
    decoded = trace_observation.decode(raw_trace, structural_pins=structural,
                                       replay_pins=replay_pins)
    trace_args = dict(collector_witness=witness, clock_before=binding.before,
        clock_after=binding.after, sample_sha256=decoded.sample_sha256, ready_ns=collector.ready_ns,
        collector_start_ns=collector.start_ns, close_started_ns=close_start,
        close_completed_ns=close_end)
    return SimpleNamespace(binding=binding, raw_sampler=raw_sampler, raw_trace=raw_trace,
        trace_args=trace_args, checkpoint=deepcopy((s.cpins, s.capture)),
        post_end_ns=host.samples[1][1]['end_ns'], host=host,
        pins=AgreementPins(structural, replay_pins, s.pins, s.cpins))


def evidence(run, *, raw_trace=None, raw_sampler=None):
    """Publish inputs for the two settled evidence roles."""
    return dict(collector_evidence=raw_trace or run.raw_trace,
                sampler_evidence=raw_sampler or run.raw_sampler)


def reencode_trace(run, **changes):
    """Wire-encode a trace with altered fields; for negative cases only."""
    return trace_observation.encode(**{**run.trace_args, **changes})


def with_pins(run, **changes):
    """Copy of the agreement pins with the sampler pins replaced."""
    return replace(run.pins, sampler=replace(run.pins.sampler, **changes))
