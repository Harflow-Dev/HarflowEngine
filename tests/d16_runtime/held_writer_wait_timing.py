"""Inert bounded timing facts around an independently owned native wait."""


class WaitTiming:
    def __init__(self, clock, interruption):
        self.clock, self.interruption = clock, interruption
        self.before_ns = self.after_ns = None
        self.faults = ()

    def sample(self, phase):
        try:
            value = self.clock()
        except BaseException as exc:
            if not isinstance(exc, Exception) and self.interruption.original is None:
                self.interruption.original = exc
            return None, (phase + '_clock_error',)
        if type(value) is not int or not 0 <= value < 2**63:
            return None, (phase + '_clock_invalid',)
        return value, ()

    def finish(self, before, *, pending=False):
        after = self.sample('after')
        faults = before[1] + after[1]
        self.faults = tuple(dict.fromkeys(self.faults + faults))
        if pending:
            return
        self.before_ns, self.after_ns = before[0], after[0]
        if (self.before_ns is not None and self.after_ns is not None
                and self.after_ns < self.before_ns):
            faults += ('wait_clock_reversed',)
        self.faults = tuple(dict.fromkeys(self.faults + faults))

    def facts(self):
        return dict(wait_before_ns=self.before_ns, wait_after_ns=self.after_ns,
                    timing_faults=self.faults)
