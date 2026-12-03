"""Bounded transport primitives; no launch or privileged execution entrypoint."""
import os


class Refusal(ValueError):
    """Preserve the attempt without another release."""


class Framer:
    """Retain a bounded prefix and frame only complete, ASCII newline rows."""
    def __init__(self, byte_cap=262144, row_cap=960, line_cap=1024):
        self.byte_cap, self.row_cap, self.line_cap = byte_cap, row_cap, line_cap
        self.raw, self.pending, self.rows = bytearray(), bytearray(), []
        self.failed, self.eof = None, False

    def feed(self, data):
        if not isinstance(data, bytes) or self.eof:
            raise Refusal('invalid stream feed')
        room = max(0, self.byte_cap - len(self.raw))
        self.raw.extend(data[:room])
        if len(data) > room:
            self.failed = 'byte_cap'
        if self.failed:
            return []
        self.pending.extend(data)
        emitted = []
        while b'\n' in self.pending:
            raw, _, rest = self.pending.partition(b'\n')
            self.pending = bytearray(rest)
            if (len(raw) + 1 > self.line_cap or len(self.rows) >= self.row_cap
                    or any(b != 9 and not 32 <= b < 127 for b in raw)):
                self.failed = 'row_cap_or_encoding'
                break
            text = raw.decode('ascii')
            self.rows.append(text)
            emitted.append(text)
        if len(self.pending) >= self.line_cap:
            self.failed = 'line_cap'
        return emitted

    def finish(self):
        self.eof = True
        if self.pending:
            self.failed = self.failed or 'incomplete_line'


class Control:
    """One nonblocking write per command; partial writes permanently refuse."""
    def __init__(self, fd, writer=os.write):
        self.fd, self.writer, self.sent, self.failed = fd, writer, set(), False

    def send(self, command):
        order = (b'arm\n', b'go\n', b'finish\n')
        if self.failed or len(self.sent) >= 3 or command != order[len(self.sent)]:
            raise Refusal('duplicate_or_invalid_control')
        self.sent.add(command)
        os.set_blocking(self.fd, False)
        try:
            count = self.writer(self.fd, command)
        except (BlockingIOError, OSError) as exc:
            self.failed = True
            raise Refusal('control_write_failed') from exc
        if count != len(command):
            self.failed = True
            raise Refusal('partial_control_write')


def same_identity(before, after):
    keys = ('boot', 'pid', 'uid', 'birth', 'path')
    return (isinstance(before, dict) and isinstance(after, dict)
            and all(k in before and before[k] == after.get(k) for k in keys)
            and before['uid'] == 503 and before['pid'] > 0
            and before.get('alive') is True and after.get('alive') is True)


def fd_bookend(before, after, descriptors):
    """Require complete lsof identity and access, including independently known D."""
    if not same_identity(before, after):
        return False
    for name in descriptors:
        left, right = before.get('fds', {}).get(name), after.get('fds', {}).get(name)
        if not isinstance(left, dict) or left != right:
            return False
        if set(left) != {'fd', 'access', 'path', 'device', 'inode'}:
            return False
        if left['access'] != ('r' if name == 'C' else 'u'):
            return False
        if not all(left.get(k) is not None for k in ('fd', 'path', 'device', 'inode')):
            return False
    return True


def tracer_chain(rows, original_pid, boot):
    """Return one root tracer only for a complete connected observed chain."""
    if not isinstance(rows, list) or not 1 <= len(rows) <= 4:
        return None
    by_pid = {r.get('pid'): r for r in rows}
    if len(by_pid) != len(rows) or original_pid not in by_pid:
        return None
    current, visited, tracer = original_pid, set(), None
    while current in by_pid and current not in visited:
        row = by_pid[current]
        visited.add(current)
        if (row.get('boot') != boot or row.get('birth') is None
                or row.get('alive') is not True or row.get('uid') != 0):
            return None
        if row.get('path') == '/usr/bin/fs_usage':
            tracer = row
        elif row.get('path') != '/usr/bin/sudo':
            return None
        children = [r['pid'] for r in rows if r.get('ppid') == current]
        if not children:
            break
        if len(children) != 1 or tracer is not None:
            return None
        current = children[0]
    return tracer if len(visited) == len(rows) else None
