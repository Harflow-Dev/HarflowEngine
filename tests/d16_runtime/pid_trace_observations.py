"""Strict independent filesystem and metadata parsers; no process launcher."""
import os
import re
import stat
from .pid_trace_host import Refusal


def parse_lsof(data, pid, expected_fds):
    """Parse only the requested p/f/a/D/i/n fields, without guessed paths."""
    if not isinstance(data, bytes) or len(data) > 262144:
        raise Refusal('lsof_capture')
    try:
        text = data.decode('ascii')
    except UnicodeError as exc:
        raise Refusal('lsof_encoding') from exc
    # -F0 adds newlines between records; newline framing is admitted as well.
    tokens = text.replace('\x00\n', '\x00').split('\x00') if '\x00' in text else text.splitlines()
    rows, current, seen_pid = {}, None, False
    for token in tokens:
        if not token:
            continue
        tag, value = token[0], token[1:]
        if tag == 'p':
            if seen_pid or value != str(pid) or current is not None:
                raise Refusal('lsof_pid')
            seen_pid = True
        elif tag == 'f':
            if not seen_pid or not re.fullmatch(r'[0-9]+', value):
                raise Refusal('lsof_fd')
            fd = int(value)
            if fd not in expected_fds or fd in rows:
                raise Refusal('lsof_fd_scope_or_duplicate')
            current = {'fd': fd}
            rows[fd] = current
        else:
            names = dict(a='access', D='device', i='inode', n='path')
            key = names.get(tag)
            if current is None or key is None or key in current:
                raise Refusal('lsof_field')
            if tag == 'D':
                if not re.fullmatch(r'0x[0-9a-fA-F]+', value):
                    raise Refusal('lsof_device')
                value = int(value, 16)
            elif tag == 'i':
                if not re.fullmatch(r'[0-9]+', value):
                    raise Refusal('lsof_inode')
                value = int(value)
            elif tag == 'a' and value not in ('u', 'r'):
                raise Refusal('lsof_access')
            elif tag == 'n' and (not value.startswith('/') or '\n' in value):
                raise Refusal('lsof_path')
            current[key] = value
    if (not seen_pid or set(rows) != set(expected_fds)
            or any(set(row) != {'fd', 'access', 'device', 'inode', 'path'} for row in rows.values())):
        raise Refusal('lsof_incomplete')
    return rows


def inventory(case, paths, *, opener=os.open, closer=os.close, statter=os.stat,
              fstat=os.fstat):
    """Open the canonical case without following its final component."""
    if os.path.realpath(case) != case or any(os.path.dirname(p) != case for p in paths.values()):
        raise Refusal('inventory_case_not_canonical')
    fd = opener(case, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        root = fstat(fd)
        result = {}
        for role, path in paths.items():
            item = statter(os.path.basename(path), dir_fd=fd, follow_symlinks=False)
            if not stat.S_ISREG(item.st_mode) or item.st_dev != root.st_dev:
                raise Refusal('inventory_not_regular_same_volume')
            result[role] = dict(path=path, device=item.st_dev, inode=item.st_ino, regular=True)
        current = statter(case, follow_symlinks=False)
        if (current.st_dev, current.st_ino) != (root.st_dev, root.st_ino):
            raise Refusal('inventory_case_changed')
        return result
    finally:
        closer(fd)


def parse_census(data):
    """Parse pinned ps pid/ppid/uid/comm output; never infer exact birth."""
    if (not isinstance(data, bytes) or not data or len(data) > 262144
            or not data.endswith(b'\n')):
        raise Refusal('census_capture')
    try:
        lines = data.decode('ascii')[:-1].split('\n')
    except UnicodeError as exc:
        raise Refusal('census_encoding') from exc
    result = []
    seen = set()
    for line in lines:
        fields = re.fullmatch(r'[ \t]*([0-9]+)[ \t]+([0-9]+)[ \t]+([0-9]+) ([ -~]+)', line)
        if fields is None or not fields[4].strip(' '):
            raise Refusal('census_fields')
        try:
            pid, ppid, uid = map(int, fields.group(1, 2, 3))
        except ValueError as exc:
            raise Refusal('census_fields') from exc
        if pid <= 0 or pid in seen:
            raise Refusal('census_identity')
        seen.add(pid)
        result.append(dict(pid=pid, ppid=ppid, uid=uid, comm=fields[4]))
    return result
