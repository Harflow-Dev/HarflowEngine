"""Conservative original-handle retention with bounded in-memory evidence."""


class Retention:
    def observe_waits(self):
        waits = self.io.waits()
        for role in ('helper', 'trace'):
            status = waits.get(role)
            if status is not None:
                previous = self.authoritative_waits.get(role)
                if previous is not None and previous != status:
                    raise ValueError('original_wait_changed')
                self.authoritative_waits[role] = status
        return dict(self.authoritative_waits)

    def retention_error(self, category, error):
        # Fixed categories bound both memory and journal traffic even when the
        # transport alternates arbitrary exception messages or exception types.
        if category in self.retention_errors:
            self.retention_errors[category] += 1
            self.retention_error_overflow += 1
            return
        self.retention_errors[category] = 1
        self.record(retention_error=category, error_type=type(error).__name__)

    def sync_registry(self):
        registry = getattr(self.io, 'registry', {})
        for role in ('helper', 'trace'):
            record = registry.get(role)
            if record is None:
                continue
            if getattr(self, role) is None:
                setattr(self, role, dict(pid=record['pid']))

    def retained(self):
        self.sync_registry()
        waits = self.observe_waits()
        known = self.absence(self.after)
        handles = all(getattr(self, role) is None or waits.get(role) is not None
                      for role in ('helper', 'trace'))
        custody = getattr(self.io, 'custody_settled', lambda: True)()
        return handles and known and custody and all(s.eof for s in self.streams.values())

    def preserve(self, error):
        self.failure = self.failure or str(error) or type(error).__name__
        self.phase = 'preservation'
        self.sync_registry()
        self.record(failure=self.failure)
        try:
            self.io.close_helper_input()
        except (Exception, KeyboardInterrupt) as exc:
            self.retention_error('control_eof', exc)
        for role in ('helper', 'trace'):
            if getattr(self, role) is None:
                for suffix in ('stdout', 'stderr'):
                    self.streams[role+'_'+suffix].finish()
        # No deadline, signals or PID waits. Missing original identities and an
        # undiscovered nested tracer chain remain unresolved after wrapper waits.
        while True:
            try:
                self.drain(self.clock()+.1)
            except (Exception, KeyboardInterrupt) as exc:
                self.retention_error('drain', exc)
            try:
                now = self.clock()
                if now-self.last_sample >= 1:
                    self.last_sample = now
                    self.after = self.sample('retention', now+.5)
            except (Exception, KeyboardInterrupt) as exc:
                self.after = None
                self.retention_error('observation', exc)
            try:
                if self.retained():
                    return
            except (Exception, KeyboardInterrupt) as exc:
                self.retention_error('settlement', exc)
            try:
                self.io.pause(.05)
            except (Exception, KeyboardInterrupt) as exc:
                self.retention_error('pause', exc)
