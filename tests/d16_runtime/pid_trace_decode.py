"""Calibration-local bounded observational parsing, without a live-format claim.

Source-derived open flags are candidates, not installed-binary qualification.
Closed physical I/O success forms have source-only candidate grammar. Other
formats retain coarse operands and never silently become noise.
The independent fault_trace scorer deliberately keeps its original grammar.
"""
import math
import re

MAX_INT = (1 << 63)-1
_SPACE = r'[ \t]+'
_CLOCK = r'([0-9]{2}):([0-9]{2}):([0-9]{2})\.([0-9]{6})'
_PREFIX = re.compile(_CLOCK + _SPACE + r'([A-Za-z][A-Za-z0-9_\[\]-]*)' + _SPACE + r'(.*)')
_SUFFIX = (_SPACE + r'(?P<duration>[0-9]+\.[0-9]+)(?:[ \t]+W)?' + _SPACE
           + r'[A-Za-z0-9_-]+(?:\.[A-Za-z0-9_-]+)*\.(?P<thread_id>[0-9]+)')
_WRITE = re.compile(_CLOCK + _SPACE + r'(write|write_nocancel)' + _SPACE
                    + r'F=([0-9]+)(?:' + _SPACE + r'B=0x([0-9a-fA-F]+)'
                    + r'|[ \t]*\[[ \t]*([0-9]+)[ \t]*\])' + _SUFFIX)
_TAIL = re.compile(r'(.*?)' + _SUFFIX)
_FD = re.compile(r'(?:^|[ \t])F=([0-9]+)(?=[ \t]|$)')
_PATH = re.compile(r'(?:^|[ \t])(/[^ \t]+)(?=[ \t]|$)')
# print_open(), pinned system_cmds source: exactly fifteen positional flags.
_OPEN_MODE = r'(?:RW|R_|_W)[C_][A_][T_][E_][N_][_lL][F_][S_][V_][X_][f_][B_][U_]'
_PHYSICAL_OP = re.compile(r'(?:RdData|WrData|RdMeta|WrMeta|PgIn|PgOut)\[[AS]N?(?:T[1-9]?U?)?P?\]')
_PHYSICAL_BODY = re.compile(
    r'D=0x([0-9a-fA-F]{8,16})[ \t]+B=0x([0-9a-fA-F]+)[ \t]+'
    r'(/dev/disk[A-Za-z0-9_-]+)(?:[ \t]+(/[^ \t]+))?')
_BODY = {
    'open': re.compile(r'F=([0-9]+)[ \t]+(?:\((' + _OPEN_MODE + r')\)[ \t]+)?(/[^ \t]+)'),
    'close': re.compile(r'F=([0-9]+)'),
    'read': re.compile(r'F=([0-9]+)[ \t]+B=0x([0-9a-fA-F]+)'),
    'fcntl': re.compile(r'F=([0-9]+)[ \t]+<(?:F_)?(FULLFSYNC|SETLK|DUPFD)>'),
    'dup2': re.compile(r'F=([0-9]+)[ \t]+(?:F=|T=)([0-9]+)'),
}


def number(text, base=10):
    value = int(text, base)
    if value > MAX_INT:
        raise ValueError('trace_operand_range')
    return value


def decode_row(text, index):
    """Keep coarse operands even when an operation's exact grammar refuses."""
    if (not isinstance(text, str) or len(text) > 1024
            or any(ord(c) != 9 and not 32 <= ord(c) < 127 for c in text)):
        raise ValueError('trace_row_bound_or_encoding')
    match = _PREFIX.fullmatch(text)
    if match is None:
        raise ValueError('unrecognized_trace_row')
    h, m, s, us = map(int, match.group(1, 2, 3, 4))
    if h > 23 or m > 59 or s > 59:
        raise ValueError('invalid_trace_clock')
    op, tail = match.group(5, 6)
    row = dict(index=index, text=text, op=op, timestamp_us=((h*60+m)*60+s)*1000000+us,
               fd=None, source=None, target=None, errno=None, path=None,
               command=None, observed_b=None, device=None, disk_block=None, open_mode=None,
               select_count=None, format_basis=None, malformed=True, format_reason='unqualified_trace_format')
    fd, path = _FD.search(tail), _PATH.search(tail)
    try:
        row['path'] = path[1] if path else None
        row['fd'] = number(fd[1]) if fd else None
        if op in ('write', 'write_nocancel'):
            return decode_write(text, row)
        suffix = _TAIL.fullmatch(tail)
        if op == 'select':
            if suffix and valid_suffix(suffix) and re.fullmatch(r'S=([01])', suffix[1]):
                row.update(select_count=int(suffix[1][2:]), errno=0, malformed=False,
                           fd=None, path=None, source=None, target=None,
                           format_basis='source_candidate', format_reason=None)
            return row
        if _PHYSICAL_OP.fullmatch(op) and suffix and valid_suffix(suffix):
            return decode_physical(suffix[1], row)
        kind = op.removesuffix('_nocancel')
        body = _BODY.get(kind)
        parsed = body.fullmatch(suffix[1]) if body is not None and suffix else None
        if parsed is not None and valid_suffix(suffix):
            fill_operands(row, kind, parsed)
            row.update(errno=0, malformed=False, format_reason=None,
                       format_basis='source_candidate' if row['open_mode'] else 'archived_synthetic')
    except ValueError:
        pass
    return row


def decode_physical(body, row):
    parsed = _PHYSICAL_BODY.fullmatch(body)
    if parsed is None:
        return row
    block, observed = number(parsed[1], 16), number(parsed[2], 16)
    row.update(device=parsed[3], path=parsed[4] or parsed[3], disk_block=block,
               observed_b=observed, errno=0, malformed=False,
               format_basis='source_candidate', format_reason=None)
    return row


def decode_write(text, row):
    match = _WRITE.fullmatch(text)
    if match is None or not valid_suffix(match):
        row['format_reason'] = 'write_format'
        return row
    fd = number(match[6])
    observed = number(match[7], 16) if match[7] is not None else None
    error = number(match[8]) if match[8] is not None else None
    if error == 0:
        return row
    row.update(fd=fd, errno=error, observed_b=observed, malformed=False, format_reason=None)
    return row


def fill_operands(row, kind, parsed):
    row['fd'] = number(parsed[1])
    if kind == 'open':
        row['open_mode'], row['path'] = parsed[2], parsed[3]
    elif kind == 'fcntl':
        row['command'] = parsed[2]
    elif kind == 'dup2':
        row.update(source=number(parsed[1]), target=number(parsed[2]))
    elif kind == 'read':
        row['observed_b'] = number(parsed[2], 16)


def valid_suffix(match):
    duration = float(match['duration'])
    return (math.isfinite(duration) and 0 <= duration <= MAX_INT
            and 0 < number(match['thread_id']) <= MAX_INT)
