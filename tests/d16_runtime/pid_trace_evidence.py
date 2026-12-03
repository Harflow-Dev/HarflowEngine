"""Conservative pure operation visibility; missing operands never come from reports."""
import datetime
import math
from .pid_trace_decode import decode_row

_NAMES = ('ready', 'write', 'ebadf', 'fullfsync', 'setlk', 'close', 'reopen', 'dup2', 'dupfd')


def marker_after_arm(row, marker, arm_wall, observed_wall):
    """Use the arm's local calendar only inside an unambiguous same-day window."""
    if not 0 <= observed_wall-arm_wall <= 2.5:
        return False
    arm = datetime.datetime.fromtimestamp(arm_wall).astimezone()
    observed = datetime.datetime.fromtimestamp(observed_wall).astimezone()
    if arm.date() != observed.date() or arm.utcoffset() != observed.utcoffset():
        return False
    start = ((arm.hour*60+arm.minute)*60+arm.second)*1000000+arm.microsecond
    end = ((observed.hour*60+observed.minute)*60+observed.second)*1000000+observed.microsecond
    return (not row.get('malformed', False) and row['op'] in ('open', 'open_nocancel') and row['path'] == marker
            and row['fd'] is not None and row['errno'] == 0
            and start < row['timestamp_us'] <= end)


def _operation(row, fds, target, marker):
    op, fd, err, cmd = (row[k] for k in ('op', 'fd', 'errno', 'command'))
    if op in ('open', 'open_nocancel') and row['path'] == marker and fd is not None and err == 0:
        return 'ready'
    if op in ('write', 'write_nocancel'):
        if fd == fds['A'] and err is None and row['observed_b'] == 12:
            return 'write'
        if fd == fds['C'] and err == 9:
            return 'ebadf'
    if op.startswith('fcntl') and err == 0:
        if fd == fds['A'] and cmd == 'FULLFSYNC':
            return 'fullfsync'
        if fd == fds['L'] and cmd == 'SETLK':
            return 'setlk'
        if fd == fds['B'] and cmd == 'DUPFD':
            return 'dupfd'
    if op in ('close', 'close_nocancel') and fd == fds['A'] and err == 0:
        return 'close'
    if op in ('open', 'open_nocancel') and row['path'] == target and fd == fds['A'] and err == 0:
        return 'reopen'
    if (op == 'dup2' and row['source'] == fds['B'] and row['target'] == fds['A'] and err == 0):
        return 'dup2'
    return None


def categorize_row(text, index, fds, target, marker):
    """Shared readiness/scoring decision; unknown formats never grant release."""
    row = decode_row(text, index)
    row['operation'] = None
    row['category'] = 'ambiguous' if row['malformed'] else 'unrelated'
    if row['malformed']:
        if row['op'] not in ('write', 'write_nocancel'):
            row['category'] = 'unqualified'
        return row
    name = _operation(row, fds, target, marker)
    row['operation'] = name
    if name == 'ready':
        row['category'] = 'ambiguous' if row['fd'] in fds.values() else 'marker'
    elif name is not None:
        row['category'] = 'operation'
    elif (row['fd'] in fds.values() or row['source'] in fds.values()
          or row['target'] in fds.values() or row['path'] in (target, marker)
          or row.get('device') in (target, marker)):
        row['category'] = 'ambiguous'
    return row


def readiness_rows(rows, fds, target, marker, *, start=0):
    """Validate the whole delivered prefix before considering any marker."""
    candidates = []
    for index, text in enumerate(rows, start):
        row = categorize_row(text, index, fds, target, marker)
        if row['category'] in ('ambiguous', 'unqualified', 'operation'):
            raise ValueError('readiness_ambiguous_or_unqualified_row')
        if row['category'] == 'marker':
            candidates.append(row)
    return candidates


def classify_rows(rows, fds, target, marker, *, go_wall=None, end_wall=None, ready_index=None):
    """Require exactly one ordered occurrence of every workload discriminator."""
    operations = {name: dict(status='absent', rows=[]) for name in _NAMES}
    ambiguous, decoded, outside, unqualified = [], [], [], []
    scoped_fds = {key: value for key, value in fds.items() if key != 'D'}
    if len(rows) > 960:
        return dict(operations=operations, decoded=[], ambiguous_rows=[],
                    outside_window_rows=[], unqualified_rows=[],
                    feasibility=dict(status='fail', reason='trace_row_bound'))
    for index, text in enumerate(rows):
        try:
            row = categorize_row(text, index, scoped_fds, target, marker)
        except ValueError:
            ambiguous.append(index)
            continue
        decoded.append(row)
        category, name = row['category'], row['operation']
        if category == 'marker':
            if ready_index is not None and index != ready_index:
                continue
        elif category == 'operation' and go_wall is not None:
            if not trace_in_window(row, go_wall, end_wall):
                outside.append(index)
                ambiguous.append(index)
                continue
        if (category in ('ambiguous', 'unqualified') and go_wall is not None
                and (row['fd'] in scoped_fds.values() or row['source'] in scoped_fds.values()
                     or row['target'] in scoped_fds.values() or row['path'] in (target, marker))
                and not trace_in_window(row, go_wall, end_wall)):
            outside.append(index)
        if category == 'operation' and name == 'dupfd' and 'D' in fds:
            scoped_fds['D'] = fds['D']
        if category in ('operation', 'marker'):
            operations[name]['rows'].append(index)
            operations[name]['status'] = 'visible'
        elif category == 'ambiguous':
            ambiguous.append(index)
        elif category == 'unqualified':
            unqualified.append(index)
            ambiguous.append(index)
    counts = [operations[name]['rows'] for name in _NAMES]
    indexes = [items[0] for items in counts if len(items) == 1]
    complete = (len(indexes) == len(_NAMES) and indexes == sorted(set(indexes))
                and not ambiguous)
    return dict(operations=operations, decoded=decoded, ambiguous_rows=ambiguous,
                outside_window_rows=outside, unqualified_rows=unqualified,
                feasibility=dict(status='pass' if complete else 'fail',
                                 reason='visible' if complete else 'missing_or_ambiguous_operations'))


def trace_in_window(row, start_wall, end_wall):
    if end_wall is None or not 0 < end_wall-start_wall <= 4.25:
        return False
    start = datetime.datetime.fromtimestamp(start_wall).astimezone()
    end = datetime.datetime.fromtimestamp(end_wall).astimezone()
    if start.date() != end.date() or start.utcoffset() != end.utcoffset():
        return False
    def micros(value):
        return ((value.hour*60+value.minute)*60+value.second)*1000000+value.microsecond
    return micros(start) < row['timestamp_us'] < micros(end)


def validate_reports(reports, receipts, fds, *, pid, spawned, go=None, deadline=None, finished=False, spawned_wall=None, go_wall=None):
    """Validate a closed ordered prefix without filling missing kernel evidence."""
    names = ('prepared', 'write', 'ebadf', 'fullfsync', 'setlk', 'reopen', 'dup2', 'dupfd', 'finished')
    if len(reports) != len(receipts) or len(reports) > len(names):
        raise ValueError('report_count')
    previous_mono, previous_wall = spawned, float('-inf')
    for index, (report, receipt) in enumerate(zip(reports, receipts)):
        name = names[index]
        if report.get('probe') != name:
            raise ValueError('report_order')
        expected = dict(probe=name)
        if name == 'prepared':
            expected.update(pid=pid, fds=fds, control=dict(stdin=0, stdout=1))
        elif name == 'write':
            expected.update(fd=fds['A'], result=12)
        elif name == 'ebadf':
            expected.update(fd=fds['C'], errno=9)
        elif name in ('fullfsync', 'setlk', 'reopen'):
            fd = fds['L'] if name == 'setlk' else fds['A']
            expected.update(fd=fd, result=fd if name == 'reopen' else 0)
        elif name == 'dup2':
            expected.update(source=fds['B'], target=fds['A'], result=fds['A'])
        elif name == 'dupfd':
            value = report.get('result')
            if type(value) is not int or value <= max(fds.values()):
                raise ValueError('dupfd_result')
            expected.update(source=fds['B'], result=value)
        if set(report) != set(expected) | {'wall', 'monotonic'}:
            raise ValueError('report_schema')
        if any(report[k] != v or type(report[k]) is not type(v) for k, v in expected.items()):
            raise ValueError('report_result')
        mono, wall = report['monotonic'], report['wall']
        if (any(type(v) not in (float, int) or not math.isfinite(v) for v in (mono, wall))
                or not previous_mono <= mono <= receipt[0] or not previous_wall <= wall <= receipt[1]):
            raise ValueError('report_clock')
        if spawned_wall is not None and wall < spawned_wall:
            raise ValueError('report_wall_before_spawn')
        if index not in (0, 8) and go_wall is not None and wall < go_wall:
            raise ValueError('report_wall_before_go')
        if index not in (0, 8) and (go is None or deadline is None or not go <= mono < deadline):
            raise ValueError('report_workload_window')
        previous_mono, previous_wall = mono, wall
    if finished and len(reports) != len(names):
        raise ValueError('missing_finish_report')
