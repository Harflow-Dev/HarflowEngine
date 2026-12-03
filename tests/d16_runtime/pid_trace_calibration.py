"""Injected PID-only supervisor; intentionally has no live launcher or CLI."""
import time
from copy import deepcopy
from .pid_trace_host import Framer, Refusal, fd_bookend, tracer_chain
from .pid_trace_binding import bound_sample, case_paths
from .pid_trace_retention import Retention
from .pid_trace_streams import drain
from .pid_trace_evidence import classify_rows, readiness_rows, marker_after_arm, validate_reports


class Calibration(Retention):
    """Retain original transport handles through failure, with no signal fallback.

    The injected transport owns every direct child, including metadata calls.
    It must preserve raw chunks before returning them, bound each poll quantum
    to 4096 bytes per stream, and never discard a child on a call exception.
    The authoritative original-handle registry remains accessible after
    post-effect setup failures. Retention reconciles it before declaring an
    unassigned role nonexistent. Metadata requires original wait and EOF proof.
    before/ready/after inventory must be independent no-follow observations
    relative to a bound canonical case directory, separate from helper FDs.
    No real transport is exposed until a later exact launch packet is reviewed.
    """
    def __init__(self, transport, *, clock=time.monotonic, wall=time.time):
        self.io, self.clock, self.wall = transport, clock, wall
        self.streams = dict(trace_stdout=Framer(), trace_stderr=Framer(4096, 4096, 4096),
                            helper_stdout=Framer(6144, 12, 512),
                            helper_stderr=Framer(4096, 4096, 4096))
        self.phase, self.failure, self.sent = 'new', None, set()
        self.reports, self.timeline, self.tracers = [], [], None
        self.receipts, self.ready_index = [], None
        self.go_mono, self.go_wall, self.end_wall = None, None, None
        self.before, self.after, self.arm_wall = None, None, None
        self.origin, self.helper, self.trace = None, None, None
        self.last_sample = float('-inf')
        self.timeline_overflow, self.retention_error_overflow = 0, 0
        self.retention_errors, self.authoritative_waits = {}, {}

    def record(self, **fields):
        try:
            self.io.journal(dict(phase=self.phase, monotonic=self.clock(),
                                 helper=self.helper, trace=self.trace, **fields))
        except (Exception, KeyboardInterrupt):
            self.failure = self.failure or 'journal_unavailable'
            if self.phase != 'preservation':
                raise Refusal(self.failure)

    def command(self, value):
        if value in self.sent or self.failure:
            raise Refusal('release_disabled_or_duplicate')
        if value == b'go\n' and self.clock() >= self.origin+2.5:
            raise Refusal('go_deadline')
        self.sent.add(value)
        self.record(command=value.decode().strip())
        self.io.command_helper(value)

    drain = drain

    def sample(self, stage, deadline):
        if self.clock() >= deadline:
            raise Refusal('metadata_deadline')
        value = self.io.sample(stage, deadline)
        if self.clock() >= deadline:
            raise Refusal('metadata_overrun')
        self.timeline.append(value)
        if len(self.timeline) > 64:
            del self.timeline[0]
            self.timeline_overflow += 1
        if self.phase != 'preservation':
            self.record(observation=value)
        return value

    def prepare(self, marker):
        self.phase = 'prepare'
        spawned = self.clock()
        self.spawned, self.spawned_wall = spawned, self.wall()
        self.helper = self.io.start_helper()
        self.record()
        deadline = spawned+5
        while not self.reports and self.clock() < deadline:
            self.drain(deadline)
            if self.clock() >= deadline:
                raise Refusal('prepared_deadline')
        if not self.reports or self.reports[0].get('probe') != 'prepared':
            raise Refusal('helper_not_prepared')
        self.before = deepcopy(self.sample('before', deadline))
        helper = self.before['helper']
        if (not bound_sample(self.before, self.paths)
                or helper.get('pid') != self.helper['pid'] or helper.get('boot') != self.before['boot']
                or self.reports[0].get('pid') != helper['pid']
                or self.reports[0].get('control') != dict(stdin=0, stdout=1)
                or not fd_bookend(helper, helper, ('A', 'B', 'C', 'L'))
                or self.reports[0].get('fds') != {k: v['fd'] for k, v in helper['fds'].items()}):
            raise Refusal('helper_binding')
        self.validate()
        self.origin = self.clock()
        self.trace = self.io.start_trace(['/usr/bin/sudo', '-n', '/usr/bin/fs_usage', '-w', '-t', '5', str(helper['pid'])])
        self.record()
        self.phase = 'armed'
        self.arm_wall = self.wall()
        self.command(b'arm\n')
        return marker

    def release(self, marker):
        deadline = self.origin+2.5
        seen = 0
        fds = {key: value['fd'] for key, value in self.before['helper']['fds'].items()}
        while self.clock() < deadline:
            self.drain(deadline)
            if self.clock() >= deadline:
                raise Refusal('readiness_deadline')
            rows = self.streams['trace_stdout'].rows
            candidates = readiness_rows(rows[seen:], fds, self.paths['target'], marker, start=seen)
            seen = len(rows)
            for row in candidates:
                index = row['index']
                if not marker_after_arm(row, marker, self.arm_wall, self.wall()):
                    continue
                observed = self.sample('ready', deadline)
                tracer = tracer_chain(observed.get('chain'), self.trace['pid'], self.before['boot'])
                if tracer is not None:
                    self.tracers = observed['chain']
                    self.record(bound_tracers=self.tracers)
                if (tracer is None or not bound_sample(observed, self.paths, self.before)
                        or not fd_bookend(self.before['helper'], observed['helper'], ('A', 'B', 'C', 'L'))):
                    raise Refusal('ready_identity_or_chain')
                self.ready_index = index
                self.go_mono, self.go_wall = self.clock(), self.wall()
                self.command(b'go\n')
                self.phase = 'workload'
                return
        raise Refusal('readiness_deadline')

    def collect(self):
        expected = ('prepared', 'write', 'ebadf', 'fullfsync', 'setlk', 'reopen', 'dup2', 'dupfd')
        while self.clock() < self.origin+8:
            self.drain(self.origin+8)
            if self.clock() >= self.origin+8:
                raise Refusal('trace_wait_or_eof_deadline')
            self.validate()
            probes = tuple(r.get('probe') for r in self.reports)
            if probes != expected[:len(probes)]:
                raise Refusal('helper_probe_order')
            if self.clock() >= self.origin+4.25 and probes != expected:
                raise Refusal('workload_deadline')
            if probes == expected and not hasattr(self, 'workload_observed'):
                self.workload_observed = self.clock()
                self.end_wall = self.wall()
                if self.workload_observed >= self.origin+4.25:
                    raise Refusal('late_workload')
            waits = self.observe_waits()
            if self.clock() >= self.origin+8:
                raise Refusal('trace_wait_or_eof_deadline')
            if waits.get('trace') is not None and all(self.streams[k].eof for k in ('trace_stdout', 'trace_stderr')):
                if probes != expected:
                    raise Refusal('incomplete_workload')
                return
        raise Refusal('trace_wait_or_eof_deadline')

    def finish(self):
        self.phase = 'finish'
        deadline = self.clock()+4
        self.after = self.sample('after', deadline)
        before, after = self.before['helper'], self.after['helper']
        d = next((r['result'] for r in self.reports if r['probe'] == 'dupfd'), None)
        if (d is None or not bound_sample(self.after, self.paths, self.before, dupfd=d)
                or not fd_bookend(before, after, ('A', 'B', 'C', 'L'))
                or after.get('fds', {}).get('D') != dict(before['fds']['B'], fd=d)
                or self.after['boot'] != self.before['boot']
                or self.after.get('custody_complete') is not True
                or self.after.get('absent') != self.tracers):
            raise Refusal('final_bookend_or_tracer_absence')
        self.command(b'finish\n')
        while self.clock() < deadline:
            self.drain(deadline)
            waits = self.observe_waits()
            if self.clock() >= deadline:
                raise Refusal('helper_wait_deadline')
            if (waits.get('helper') is not None
                    and all(self.streams[k].eof for k in ('helper_stdout', 'helper_stderr'))):
                self.validate(finished=True)
                final = self.sample('settled', deadline)
                if not self.absence(final):
                    raise Refusal('final_helper_census')
                self.after = final
                return
        raise Refusal('helper_wait_deadline')

    def validate(self, *, finished=False):
        helper = (self.before or {}).get('helper', {})
        fds = {k: v['fd'] for k, v in helper.get('fds', {}).items()}
        validate_reports(self.reports, self.receipts, fds, pid=self.helper['pid'],
                         spawned=self.spawned, go=self.go_mono,
                         deadline=None if self.origin is None else self.origin+4.25,
                         finished=finished, spawned_wall=self.spawned_wall, go_wall=self.go_wall)

    def absence(self, sample):
        if not sample or sample.get('custody_complete') is not True:
            return False
        if self.before is not None and sample.get('boot') != self.before.get('boot'):
            return False
        if self.trace is not None and (self.tracers is None or sample.get('absent') != self.tracers):
            return False
        if self.helper is not None:
            original = (self.before or {}).get('helper')
            if original is None or sample.get('helper_absent') != original:
                return False
        return True

    def run(self, *, target, marker, lease):
        self.paths = case_paths(target, marker, lease)
        try:
            self.prepare(marker)
            self.release(marker)
            self.collect()
            self.finish()
        except (Exception, KeyboardInterrupt) as exc:
            self.preserve(exc)
        observed_fds = (self.before or {}).get('helper', {}).get('fds', {})
        fds = {k: v['fd'] for k, v in observed_fds.items() if isinstance(v, dict) and 'fd' in v}
        # A report may only expand refusal scope here; it never supplies a
        # missing kernel operand or operation discriminator.
        for report in self.reports:
            d = report.get('result') if report.get('probe') == 'dupfd' else None
            if type(d) is int and d >= 3 and d not in fds.values():
                fds['D'] = d
        if not all(k in fds for k in ('A', 'B', 'C', 'L')):
            fds = {}
        evidence = classify_rows(self.streams['trace_stdout'].rows, fds, target, marker,
                                 go_wall=self.go_wall, end_wall=self.end_wall, ready_index=self.ready_index) if fds else dict(operations={}, feasibility=dict(status='fail', reason='no_binding'))
        waits = dict(self.authoritative_waits)
        if self.go_wall is None or self.end_wall is None:
            evidence['feasibility'] = dict(status='fail', reason='no_complete_workload_window')
        custody = getattr(self.io, 'custody_settled', lambda: True)()
        clean = (not self.failure and custody and waits == dict(helper=0, trace=0)
                 and all(s.eof and not s.failed for s in self.streams.values())
                 and not self.streams['trace_stderr'].raw and not self.streams['helper_stderr'].raw)
        evidence.update(settlement=dict(status='settled', reason=self.failure or 'original_waits',
                                        direct_waits=waits, timeline=self.timeline,
                                        timeline_overflow=self.timeline_overflow,
                                        retention_errors=self.retention_errors,
                                        retention_error_overflow=self.retention_error_overflow),
                        verdict='pass' if clean and evidence['feasibility']['status'] == 'pass' else 'fail')
        self.phase = 'settled'
        try:
            self.record(result=evidence)
        except (Exception, KeyboardInterrupt):
            evidence['verdict'] = 'fail'
            evidence['settlement']['reason'] = self.failure or 'journal_unavailable'
        return evidence
