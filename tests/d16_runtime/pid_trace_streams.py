"""Consume an entire returned poll batch before reporting its first failure."""
import json
from .pid_trace_host import Refusal


PROBES = {'prepared', 'write', 'ebadf', 'fullfsync', 'setlk', 'reopen',
          'dup2', 'dupfd', 'finished'}


def reports(owner, rows):
    first = None
    for row in rows:
        try:
            report = json.loads(row)
            probe = report.get('probe') if isinstance(report, dict) else None
            if (not isinstance(probe, str) or probe not in PROBES
                    or any(r['probe'] == probe for r in owner.reports)):
                raise Refusal('helper_report_shape_or_duplicate')
            owner.reports.append(report)
            owner.receipts.append((owner.clock(), owner.wall()))
        except (Exception, KeyboardInterrupt) as exc:
            if first is None:
                first = exc
    if first is not None:
        raise first


def drain(self, deadline):
    # The transport must return a finite batch of at most 16 events. Even an
    # injected violating batch is consumed completely to retain all delivered EOF.
    events = self.io.poll(deadline)
    first = Refusal('poll_quantum') if len(events) > 16 else None
    for event in events:
        try:
            name = event['stream']
            stream = self.streams[name]
            if event.get('eof'):
                stream.finish()
                continue
            data = event['data']
            if len(data) > 4096 and first is None:
                first = Refusal('poll_byte_quantum')
            rows = stream.feed(data)
            if name == 'helper_stdout':
                reports(self, rows)
            if stream.failed:
                raise Refusal(stream.failed)
        except (Exception, KeyboardInterrupt) as exc:
            if first is None:
                first = exc
    if first is not None:
        raise first
