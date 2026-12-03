"""Immutable phase admission and bounded durable host journal."""
import json
import os
import time
from .case import encode
from .mounted_commands import HostCommands
from .policy import CustodyError

PHASES = {'setup': 240, 'pressure': 90, 'restoration': 30, 'settlement': 220}


class Budget:
    def __init__(self, *, clock=time.monotonic, overall=None, phases=None, stop=None, on_enter=None):
        self.clock = clock
        self.overall = overall if overall is not None else clock() + 600
        self.phases = dict(phases or {})
        self.stop = stop or (lambda: False)
        self.phase = None
        self.on_enter = on_enter or (lambda phase, deadline: None)

    def enter(self, phase):
        if phase not in PHASES:
            raise CustodyError('unknown APFS phase')
        self.check()
        order = list(PHASES)
        if self.phase is not None and order.index(phase) <= order.index(self.phase):
            raise CustodyError('phase repeat/reorder')
        if phase not in self.phases:
            self.phases[phase] = min(self.overall, self.clock() + PHASES[phase])
        self.phase = phase
        self.check()
        self.on_enter(phase, self.phases[phase])
        self.check()
        return self.phases[phase]

    def check(self, *, overall_only=False):
        deadline = self.overall if overall_only or self.phase is None else min(
            self.overall, self.phases[self.phase])
        if self.stop() or self.clock() >= deadline:
            raise CustodyError('stop/immutable phase deadline; preserve')
        return deadline

    def retire_preparation(self, journal):
        if self.phase != 'setup':
            raise CustodyError('only completed controller preparation may retire')
        self.check()
        journal('controller-preparation-retired', deadline=self.phases['setup'],
                worker_phase_authority='original control protocol', overall=self.overall)
        self.check()
        self.phase = None

    def command(self, timeout):
        deadline = self.check()
        if self.clock() + timeout + 5 >= deadline:
            raise CustodyError('unchanged command timeout plus observation cannot fit')


class Commands(HostCommands):
    """Healthy command argv remain unchanged; this subclass is restoration-only."""
    def __init__(self, *args, budget, **kwargs):
        self.budget, self.journal_bytes = budget, 0
        super().__init__(*args, **kwargs)
        factory = self.popen
        def admitted_spawn(*argv, **options):
            self.budget.command(self.pending_timeout)
            return factory(*argv, **options)
        self.popen = admitted_spawn

    def journal(self, event, **value):
        record = dict(event=event, at=self.clock(), **value)
        data = json.dumps(record, default=encode) + '\n'
        size = len(data.encode())
        if self.journal_bytes + size > 2 * 1024 ** 2:
            self.failed = True
            raise CustodyError('host journal cap; preserve')
        self.journal_bytes += size
        self.events.append(record)
        if self.log is not None:
            self.log.write(data)
            self.log.flush()
            os.fsync(self.log.fileno())

    def run(self, argv, timeout, stdin=b'', allowed=(0,), *, probe=False):
        self.budget.command(timeout)
        self.pending_timeout = timeout
        result = super().run(argv, timeout, stdin, allowed, probe=probe)
        self.budget.check()
        return result
